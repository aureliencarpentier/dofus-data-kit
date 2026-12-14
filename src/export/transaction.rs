use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io,
    path::Path,
};

use serde::{Deserialize, Serialize};

use super::{MANIFEST_FILE, Manifest, manifest::file_exists, remove_if_present};
use crate::{At, Client, Event, Result, collections::COLLECTIONS, invalid, json_error};

const LOCK: &str = ".dofusdb.lock";
const TRANSACTION: &str = ".dofusdb-transaction";
const JOURNAL: &str = "journal.json";
const COMMITTED: &str = "committed.json";
const BACKUP: &str = "previous";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    format: String,
    // Filename -> did an original file exist?
    files: BTreeMap<String, bool>,
}

pub(super) fn acquire_writer(destination: &Path) -> Result<File> {
    fs::create_dir_all(destination).at("create output directory", destination)?;
    let path = destination.join(LOCK);
    file_exists(&path)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .at("open lock", &path)?;
    lock.try_lock()
        .map_err(|error| invalid(format!("could not lock {}: {error}", destination.display())))?;
    let transaction = destination.join(TRANSACTION);
    if transaction_exists(&transaction)? {
        let committed = file_exists(&transaction.join(COMMITTED))?;
        let journal = read_journal(&transaction, committed)?;
        if !committed {
            restore(destination, &transaction, &journal)?;
        }
        retire(destination, &transaction)?;
    }
    Ok(lock)
}

pub(super) fn acquire_reader(destination: &Path) -> Result<Option<File>> {
    let path = destination.join(LOCK);
    let lock = if file_exists(&path)? {
        let lock = File::open(&path).at("open lock", &path)?;
        lock.try_lock_shared().map_err(|error| {
            invalid(format!("could not lock {}: {error}", destination.display()))
        })?;
        Some(lock)
    } else {
        None
    };
    let transaction = destination.join(TRANSACTION);
    if transaction_exists(&transaction)? && !file_exists(&transaction.join(COMMITTED))? {
        return Err(invalid(format!(
            "unfinished publication in {}; run fetch or update to recover it",
            destination.display()
        )));
    }
    Ok(lock)
}

// A copied export can be read from read-only media. A cooperating writer
// creates the permanent lock file before touching any managed file, so discard
// a lockless read if a writer could have started while it was in progress.
pub(super) fn finish_read(directory: &Path, lock: Option<File>) -> Result<()> {
    if lock.is_none() && file_exists(&directory.join(LOCK))? {
        return Err(invalid(format!(
            "a writer opened {} during the read; retry the operation",
            directory.display()
        )));
    }
    Ok(())
}

pub(super) fn publish(
    destination: &Path,
    stage: &Path,
    previous: Option<&Manifest>,
    next: &Manifest,
    client: &Client,
) -> Result<()> {
    let old: BTreeSet<&str> = previous
        .into_iter()
        .flat_map(|manifest| {
            manifest
                .collections
                .values()
                .map(|entry| entry.file.as_str())
                .chain([MANIFEST_FILE])
        })
        .collect();
    let new: BTreeSet<&str> = next
        .collections
        .values()
        .map(|entry| entry.file.as_str())
        .chain([MANIFEST_FILE])
        .collect();
    let backup = stage.join(BACKUP);
    fs::create_dir(&backup).at("create backup directory", &backup)?;
    let mut journal = Journal {
        format: "dofusdb-fetcher/1".into(),
        files: BTreeMap::new(),
    };
    for name in old.union(&new) {
        let path = destination.join(name);
        let exists = file_exists(&path)?;
        if exists {
            if !old.contains(name) {
                return Err(invalid(format!(
                    "refusing to overwrite an unmanaged file at {}",
                    path.display()
                )));
            }
            copy_atomic(&path, &backup, name)?;
        }
        journal.files.insert((*name).into(), exists);
    }
    let marker = stage.join(JOURNAL);
    let file = File::create(&marker).at("create", &marker)?;
    serde_json::to_writer(&file, &journal)
        .map_err(|error| json_error(marker.display().to_string(), error))?;
    file.sync_all().at("sync", &marker)?;
    drop(file);
    sync_dir(&backup)?;
    sync_dir(stage)?;

    let transaction = destination.join(TRANSACTION);
    fs::rename(stage, &transaction).at("activate export transaction in", destination)?;
    let result = (|| {
        sync_dir(destination)?;
        for name in new.iter().copied().filter(|name| *name != MANIFEST_FILE) {
            copy_atomic(&transaction.join(name), destination, name)?;
        }
        for name in old.difference(&new) {
            remove_if_present(&destination.join(name))?;
        }
        copy_atomic(&transaction.join(MANIFEST_FILE), destination, MANIFEST_FILE)?;
        sync_dir(destination)?;
        fs::rename(transaction.join(JOURNAL), transaction.join(COMMITTED))
            .at("commit publication in", &transaction)
    })();

    if let Err(error) = result {
        restore(destination, &transaction, &journal).map_err(|restore| {
            invalid(format!(
                "{error}; rollback could not finish: {restore}; the next write will retry recovery"
            ))
        })?;
        retire(destination, &transaction)?;
        return Err(error);
    }
    if let Err(error) = sync_dir(&transaction).and_then(|()| retire(destination, &transaction)) {
        client.emit(Event::Warning {
            message: format!(
                "export committed; transaction cleanup will be retried on the next write: {error}"
            ),
        });
    }
    Ok(())
}

fn read_journal(transaction: &Path, committed: bool) -> Result<Journal> {
    let marker = transaction.join(if committed { COMMITTED } else { JOURNAL });
    if !file_exists(&marker)? {
        return Err(invalid(format!(
            "unrecognized directory at {}; move it before retrying",
            transaction.display()
        )));
    }
    let file = File::open(&marker).at("open", &marker)?;
    let journal: Journal = serde_json::from_reader(file)
        .map_err(|error| json_error(marker.display().to_string(), error))?;
    if journal.format != "dofusdb-fetcher/1"
        || !journal.files.contains_key(MANIFEST_FILE)
        || journal.files.keys().any(|name| {
            name != MANIFEST_FILE
                && !COLLECTIONS
                    .iter()
                    .any(|collection| *name == format!("{}.json", collection.name))
        })
    {
        return Err(invalid(format!(
            "invalid recovery journal at {}",
            marker.display()
        )));
    }
    Ok(journal)
}

fn restore(destination: &Path, transaction: &Path, journal: &Journal) -> Result<()> {
    let backup = transaction.join(BACKUP);
    if !transaction_exists(&backup)? {
        return Err(invalid(format!(
            "missing rollback directory {}",
            backup.display()
        )));
    }
    for (name, existed) in &journal.files {
        if *existed && !file_exists(&backup.join(name))? {
            return Err(invalid(format!("missing rollback file {name}")));
        }
    }
    let order = journal
        .files
        .keys()
        .filter(|name| name.as_str() != MANIFEST_FILE)
        .map(String::as_str)
        .chain([MANIFEST_FILE]);
    for name in order {
        let original = backup.join(name);
        if journal.files[name] {
            copy_atomic(&original, destination, name)?;
        } else {
            remove_if_present(&destination.join(name))?;
        }
    }
    sync_dir(destination)
}

fn copy_atomic(source: &Path, destination: &Path, name: &str) -> Result<()> {
    let path = destination.join(name);
    let mut temp = tempfile::Builder::new()
        .prefix(".dofusdb-file-")
        .tempfile_in(destination)
        .at("create temporary file in", destination)?;
    io::copy(&mut File::open(source).at("open", source)?, &mut temp).at("copy", source)?;
    temp.as_file().sync_all().at("sync", temp.path())?;
    temp.persist(&path)
        .map_err(|error| error.error)
        .at("replace", &path)?;
    Ok(())
}

fn retire(destination: &Path, transaction: &Path) -> Result<()> {
    let garbage = tempfile::Builder::new()
        .prefix(".dofusdb-cleanup-")
        .tempdir_in(destination)
        .at("create cleanup directory in", destination)?;
    fs::rename(transaction, garbage.path().join("transaction"))
        .at("retire transaction in", destination)?;
    sync_dir(destination)?;
    garbage.close().at("clean up transaction in", destination)
}

fn transaction_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(true),
        Ok(_) => Err(invalid(format!(
            "expected a directory at {}",
            path.display()
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).at("inspect", path),
    }
}

fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        File::open(path)
            .at("open directory", path)?
            .sync_all()
            .at("sync directory", path)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ApiOptions,
        export::{
            CollectionEntry, compare,
            manifest::{file_info, write_manifest},
            validate,
        },
    };

    fn fixture(directory: &Path, records: &str, count: usize) -> Manifest {
        let file = "items.json";
        let path = directory.join(file);
        fs::write(&path, records).unwrap();
        let (size_bytes, sha256) = file_info(&path).unwrap();
        let record = CollectionEntry {
            file: file.into(),
            endpoint: "/items".into(),
            count,
            size_bytes,
            sha256,
            filters: Default::default(),
        };
        let manifest = Manifest::new(
            "https://api.dofusdb.fr",
            Some("synthetic".into()),
            false,
            BTreeMap::from([("items".into(), record)]),
        );
        write_manifest(directory, &manifest).unwrap();
        manifest
    }

    #[test]
    fn replacement_and_integrity_work_without_network() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let old_dir = dir.join("old");
        fs::create_dir(&old_dir).unwrap();
        let old_manifest = fixture(&old_dir, r#"[{"id":1,"value":null}]"#, 1);
        let stage = tempfile::tempdir_in(dir).unwrap();
        let new_manifest = fixture(stage.path(), r#"[{"id":1,"value":null},{"id":2}]"#, 2);
        let out = dir.join("out");
        fs::create_dir(&out).unwrap();
        fs::copy(old_dir.join(MANIFEST_FILE), out.join(MANIFEST_FILE)).unwrap();
        fs::copy(old_dir.join("items.json"), out.join("items.json")).unwrap();
        fs::write(out.join("notes.txt"), "preserve").unwrap();
        let client = Client::new(ApiOptions::default()).unwrap();
        let lock = acquire_writer(&out).unwrap();
        assert!(acquire_writer(&out).is_err());
        publish(
            &out,
            stage.path(),
            Some(&old_manifest),
            &new_manifest,
            &client,
        )
        .unwrap();
        drop(lock);
        assert_eq!(validate(&out).unwrap().collections["items"].count, 2);
        let diff = compare(&old_dir, &out, true).unwrap();
        assert_eq!(diff.collections["items"].added, 1);
        assert_eq!(diff.collections["items"].modified, 0);
        assert_eq!(
            fs::read_to_string(out.join("notes.txt")).unwrap(),
            "preserve"
        );
        fs::write(out.join("items.json"), b"[null]").unwrap();
        assert!(
            validate(&out)
                .unwrap_err()
                .to_string()
                .contains("SHA-256 mismatch")
        );
    }

    #[test]
    fn copied_exports_detect_the_first_writer() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        fixture(path, "[]", 0);
        let reader = acquire_reader(path).unwrap();
        assert!(reader.is_none());
        let writer = acquire_writer(path).unwrap();
        assert!(validate(path).unwrap_err().to_string().contains("lock"));
        drop(writer);
        assert!(finish_read(path, reader).is_err());
        validate(path).unwrap();
    }

    #[test]
    fn publication_rolls_back_if_staged_collection_or_manifest_cannot_be_copied() {
        for missing in ["items.json", MANIFEST_FILE] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path();
            let old = fixture(path, r#"[{"id":1}]"#, 1);
            let original = fs::read(path.join(MANIFEST_FILE)).unwrap();
            let stage = tempfile::tempdir_in(path).unwrap();
            let new = fixture(stage.path(), r#"[{"id":2}]"#, 1);
            fs::remove_file(stage.path().join(missing)).unwrap();
            let client = Client::new(ApiOptions::default()).unwrap();
            let writer = acquire_writer(path).unwrap();
            assert!(publish(path, stage.path(), Some(&old), &new, &client).is_err());
            assert!(!path.join(TRANSACTION).exists());
            drop(writer);
            assert_eq!(fs::read(path.join(MANIFEST_FILE)).unwrap(), original);
            assert_eq!(
                fs::read_to_string(path.join("items.json")).unwrap(),
                r#"[{"id":1}]"#
            );
            validate(path).unwrap();
        }
    }

    #[test]
    fn committed_journal_is_cleaned_without_rollback() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let transaction = path.join(TRANSACTION);
        fs::create_dir(&transaction).unwrap();
        fixture(path, r#"[{"id":2}]"#, 1);
        let journal = Journal {
            format: "dofusdb-fetcher/1".into(),
            files: BTreeMap::from([(MANIFEST_FILE.into(), true)]),
        };
        fs::write(
            transaction.join(COMMITTED),
            serde_json::to_vec(&journal).unwrap(),
        )
        .unwrap();
        validate(path).unwrap();
        drop(acquire_writer(path).unwrap());
        assert!(!transaction.exists());
        validate(path).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn publication_refuses_unmanaged_files_and_symlinks() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let client = Client::new(ApiOptions::default()).unwrap();
        let stage = tempfile::tempdir_in(path).unwrap();
        let next = fixture(stage.path(), "[]", 0);
        let target = path.join("notes.txt");
        fs::write(&target, b"preserve").unwrap();
        let conflict = path.join("items.json");
        fs::write(&conflict, b"unmanaged").unwrap();
        let _writer = acquire_writer(path).unwrap();
        assert!(publish(path, stage.path(), None, &next, &client).is_err());
        assert_eq!(fs::read(&conflict).unwrap(), b"unmanaged");
        fs::remove_file(&conflict).unwrap();
        std::os::unix::fs::symlink(&target, &conflict).unwrap();
        let stage = tempfile::tempdir_in(path).unwrap();
        fixture(stage.path(), "[]", 0);
        assert!(publish(path, stage.path(), None, &next, &client).is_err());
        assert!(conflict.is_symlink());
        assert_eq!(fs::read(&target).unwrap(), b"preserve");
        assert!(!path.join(TRANSACTION).exists());
    }

    #[test]
    fn next_writer_recovers_an_interrupted_publication() {
        let work = tempfile::tempdir().unwrap();
        let directory = work.path();
        let transaction = directory.join(TRANSACTION);
        let backup = transaction.join(BACKUP);
        fs::create_dir_all(&backup).unwrap();
        fixture(&backup, r#"[{"id":1}]"#, 1);
        let journal = Journal {
            format: "dofusdb-fetcher/1".into(),
            files: BTreeMap::from([
                (MANIFEST_FILE.into(), true),
                ("items.json".into(), true),
                ("effects.json".into(), false),
            ]),
        };
        fs::write(
            transaction.join(JOURNAL),
            serde_json::to_vec(&journal).unwrap(),
        )
        .unwrap();
        fs::write(directory.join("items.json"), r#"[{"id":2}]"#).unwrap();
        fs::write(directory.join("effects.json"), b"[]").unwrap();
        fs::write(directory.join("unrelated.txt"), b"keep").unwrap();
        assert!(
            validate(directory)
                .unwrap_err()
                .to_string()
                .contains("unfinished publication")
        );
        drop(acquire_writer(directory).unwrap());
        assert!(!transaction.exists());
        assert!(!directory.join("effects.json").exists());
        assert_eq!(
            fs::read_to_string(directory.join("items.json")).unwrap(),
            r#"[{"id":1}]"#
        );
        assert_eq!(
            fs::read_to_string(directory.join("unrelated.txt")).unwrap(),
            "keep"
        );
        validate(directory).unwrap();
    }
}
