//! Dataset acquisition, publication and offline inspection.
mod diff;
mod manifest;
mod transaction;

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufWriter, Write},
    path::Path,
    time::Instant,
};

use futures_util::{StreamExt, TryStreamExt, stream};

use crate::{
    At, Client, Collection, Error, Event, Filters, Result, Selection, collections, invalid,
    json::write_record,
};

pub use diff::{CollectionDiff, Coverage, DatasetDiff, compare};
pub use manifest::{
    CollectionEntry, Generator, MANIFEST_FILE, Manifest, SCHEMA_VERSION, Source, read_manifest,
    validate,
};
use manifest::{file_info, load_manifest, validate_unlocked, write_manifest};
use transaction::{acquire_writer, publish};

/// Collection selection and output formatting for a dataset.
#[derive(Clone, Debug)]
pub struct Dataset {
    pub selection: Selection,
    pub pretty: bool,
}

impl Dataset {
    /// Recover the acquisition and formatting options recorded in a manifest.
    pub fn from_manifest(manifest: &Manifest) -> Self {
        Self {
            selection: manifest
                .collections
                .iter()
                .map(|(name, entry)| (name.clone(), entry.filters.clone()))
                .collect(),
            pretty: manifest.pretty,
        }
    }

    fn validate(&self) -> Result<()> {
        if self.selection.is_empty() {
            return Err(invalid("select at least one collection or use --all"));
        }
        for (name, filters) in &self.selection {
            collections::collection(name)?;
            collections::validate_filters(filters)?;
        }
        Ok(())
    }
}

/// Acquisition safeguards shared by fetch and update.
#[derive(Clone, Copy, Debug, Default)]
pub struct AcquisitionOptions {
    /// Allow removal of collections or potentially narrower filter coverage.
    pub replace: bool,
    /// Require a known, unchanged game version for publication.
    pub require_version: bool,
}

/// Download a complete dataset with coverage protection and permissive version lookup.
pub async fn fetch(client: &Client, destination: &Path, dataset: &Dataset) -> Result<Manifest> {
    fetch_with_options(client, destination, dataset, AcquisitionOptions::default()).await
}

/// Download a complete dataset using the requested safeguards.
pub async fn fetch_with_options(
    client: &Client,
    destination: &Path,
    dataset: &Dataset,
    options: AcquisitionOptions,
) -> Result<Manifest> {
    dataset.validate()?;
    let _lock = acquire_writer(destination)?;
    let previous = load_manifest(destination)?;
    check_coverage(previous.as_ref(), dataset, options)?;
    collect(
        client,
        destination,
        dataset,
        previous.as_ref(),
        None,
        options,
    )
    .await
}

fn check_coverage(
    previous: Option<&Manifest>,
    desired: &Dataset,
    options: AcquisitionOptions,
) -> Result<()> {
    let Some(previous) = previous.filter(|_| !options.replace) else {
        return Ok(());
    };
    let mut changes = Vec::new();
    for (name, entry) in &previous.collections {
        match desired.selection.get(name) {
            None => changes.push(format!("remove {name}")),
            Some(filters) if !filters.is_empty() && *filters != entry.filters => {
                changes.push(format!("change filter coverage for {name}"));
            }
            Some(_) => {}
        }
    }
    if changes.is_empty() {
        return Ok(());
    }
    Err(Error::Replacement(format!(
        "Operation would {}",
        changes.join(", ")
    )))
}

/// Return whether the local export is missing, unchanged, different or of unknown version.
pub async fn check(client: &Client, local: Option<&Manifest>) -> Check {
    let remote = client.version().await;
    let (remote_version, remote_error) = match remote {
        Ok(version) => (Some(version.game_version), None),
        Err(error) => (None, Some(error.to_string())),
    };
    let local_version = local.and_then(|m| m.game_version.clone());
    let status = match (&local_version, &remote_version) {
        _ if local.is_none() => CheckStatus::Missing,
        (Some(a), Some(b)) if a == b => CheckStatus::Current,
        (Some(_), Some(_)) => CheckStatus::Different,
        _ => CheckStatus::Unknown,
    };
    Check {
        status,
        local_version,
        remote_version,
        remote_error,
    }
}

/// Result of comparing local and remote game versions.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Current,
    Different,
    Missing,
    Unknown,
}

/// Machine-readable result of a version-only check.
#[derive(Debug, serde::Serialize)]
pub struct Check {
    pub status: CheckStatus,
    pub local_version: Option<String>,
    pub remote_version: Option<String>,
    pub remote_error: Option<String>,
}

/// Outcome of an update operation, with its current manifest.
#[derive(Debug, serde::Serialize)]
pub struct Update {
    pub updated: bool,
    pub reason: &'static str,
    pub manifest: Manifest,
}

/// Update a destination when its version, acquisition settings or integrity change.
///
/// Supply a complete desired dataset, or pass `None` to reuse the current manifest's
/// selection. A failed version lookup alone keeps a sound, matching export intact.
pub async fn update(
    client: &Client,
    destination: &Path,
    dataset: Option<&Dataset>,
    force: bool,
) -> Result<Update> {
    update_with(destination, force, |_| {
        Ok((client.clone(), dataset.cloned()))
    })
    .await
}

/// Resolve update settings against the manifest while holding the writer lock.
///
/// This is useful for frontends that merge configuration with the existing
/// dataset selection and provenance. The resolver is called after recovery of
/// any interrupted publication. Keep the resolver synchronous and short-lived.
pub async fn update_with<E>(
    destination: &Path,
    force: bool,
    resolve: impl FnOnce(Option<&Manifest>) -> std::result::Result<(Client, Option<Dataset>), E>,
) -> std::result::Result<Update, E>
where
    E: From<crate::Error>,
{
    update_with_options(destination, force, AcquisitionOptions::default(), resolve).await
}

/// Resolve update settings under the writer lock and apply explicit acquisition safeguards.
pub async fn update_with_options<E>(
    destination: &Path,
    force: bool,
    options: AcquisitionOptions,
    resolve: impl FnOnce(Option<&Manifest>) -> std::result::Result<(Client, Option<Dataset>), E>,
) -> std::result::Result<Update, E>
where
    E: From<crate::Error>,
{
    let _lock = acquire_writer(destination)?;
    let previous = load_manifest(destination)?;
    let (client, dataset) = resolve(previous.as_ref())?;
    update_locked(&client, destination, dataset, force, previous, options)
        .await
        .map_err(E::from)
}

async fn update_locked(
    client: &Client,
    destination: &Path,
    dataset: Option<Dataset>,
    force: bool,
    previous: Option<Manifest>,
    options: AcquisitionOptions,
) -> Result<Update> {
    let desired = dataset
        .or_else(|| previous.as_ref().map(Dataset::from_manifest))
        .ok_or_else(|| {
            invalid("no local manifest or collection selection; run 'dofusdk fetch' first or configure the dataset")
        })?;
    desired.validate()?;
    check_coverage(previous.as_ref(), &desired, options)?;
    let mut initial_version = None;
    let reason = match &previous {
        _ if force => "forced",
        None => "missing",
        Some(local)
            if local.source.base_url != client.base_url()
                || local.pretty != desired.pretty
                || Dataset::from_manifest(local).selection != desired.selection =>
        {
            "configuration_changed"
        }
        Some(_) if validate_unlocked(destination).is_err() => "invalid_local_data",
        Some(local) => {
            let remote = client
                .version()
                .await
                .map_err(|source| Error::Version {
                    operation: "could not determine whether an update is needed",
                    source: Box::new(source),
                })?
                .game_version;
            if local.game_version.as_ref() == Some(&remote) {
                return Ok(Update {
                    updated: false,
                    reason: "current",
                    manifest: local.clone(),
                });
            }
            initial_version = Some(remote);
            if local.game_version.is_some() {
                "version_changed"
            } else {
                "local_version_unknown"
            }
        }
    };
    let manifest = collect(
        client,
        destination,
        &desired,
        previous.as_ref(),
        initial_version,
        options,
    )
    .await?;
    Ok(Update {
        updated: true,
        reason,
        manifest,
    })
}

async fn collect(
    client: &Client,
    destination: &Path,
    dataset: &Dataset,
    previous: Option<&Manifest>,
    initial_version: Option<String>,
    options: AcquisitionOptions,
) -> Result<Manifest> {
    let stage = tempfile::Builder::new()
        .prefix(".dofusdb-stage-")
        .tempdir_in(destination)
        .at("create staging directory in", destination)?;
    let before = match initial_version {
        Some(version) => Some(version),
        None => match client.version().await {
            Ok(version) => Some(version.game_version),
            Err(source) if options.require_version => {
                return Err(Error::Version {
                    operation: "game version required before download",
                    source: Box::new(source),
                });
            }
            Err(error) => {
                client.emit(Event::Warning {
                    message: format!("game version unavailable before fetch: {error}"),
                });
                None
            }
        },
    };
    client.emit(Event::Version {
        game_version: before.clone(),
    });
    let collections: BTreeMap<String, CollectionEntry> = stream::iter(dataset.selection.iter())
        .map(|(name, filters)| {
            let stage = stage.path();
            async move {
                let collection = collections::collection(name)?;
                let entry = download(client, stage, collection, filters, dataset.pretty).await?;
                Ok((name.clone(), entry))
            }
        })
        .buffer_unordered(client.concurrency())
        .try_collect()
        .await?;

    let manifest = Manifest::new(
        client.base_url(),
        before.clone(),
        dataset.pretty,
        collections,
    );
    write_manifest(stage.path(), &manifest)?;
    validate_unlocked(stage.path())?;
    let after = client.version().await;
    if let Some(expected) = &before {
        let version = after.map_err(|source| Error::Version {
            operation: "cannot confirm game version before publication",
            source: Box::new(source),
        })?;
        if version.game_version != *expected {
            return Err(Error::VersionChanged(format!(
                "game version changed from {expected:?} to {:?} during download; retry the fetch",
                version.game_version
            )));
        }
    }
    publish(destination, stage.path(), previous, &manifest, client)?;
    Ok(manifest)
}

async fn download(
    client: &Client,
    stage: &Path,
    collection: &Collection,
    filters: &Filters,
    pretty: bool,
) -> Result<CollectionEntry> {
    let started = Instant::now();
    let file = format!("{}.json", collection.name);
    let path = stage.join(&file);
    let mut writer = BufWriter::new(File::create(&path).at("create", &path)?);
    let mut first = true;
    writer.write_all(b"[").at("write", &path)?;
    let count = client
        .pages(collection, filters, |records| {
            for record in records {
                if !first {
                    writer.write_all(b",").at("write", &path)?;
                }
                if pretty {
                    writer.write_all(b"\n  ").at("write", &path)?;
                }
                write_record(&mut writer, record, pretty).at("write", &path)?;
                first = false;
            }
            Ok(())
        })
        .await?;
    if pretty && !first {
        writer.write_all(b"\n").at("write", &path)?;
    }
    writer.write_all(b"]\n").at("write", &path)?;
    writer.flush().at("flush", &path)?;
    writer.get_ref().sync_all().at("sync", &path)?;
    drop(writer);
    let (size_bytes, sha256) = file_info(&path)?;
    client.emit(Event::Complete {
        collection: collection.name,
        count,
        size_bytes,
        elapsed: started.elapsed(),
    });
    Ok(CollectionEntry {
        file,
        endpoint: collection.endpoint.into(),
        count,
        size_bytes,
        sha256,
        filters: filters.clone(),
    })
}

pub(super) fn remove_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result.at("remove", path),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use serde_json::json;

    use super::*;
    use crate::COLLECTIONS;

    #[tokio::test]
    async fn version_policy_covers_every_initial_and_final_outcome() {
        for (initial, final_version, permissive, strict) in [
            (Some("A"), Some("A"), true, true),
            (Some("A"), Some("B"), false, false),
            (Some("A"), None, false, false),
            (None, Some("A"), true, false),
            (None, None, true, false),
        ] {
            for require_version in [false, true] {
                let work = tempfile::tempdir().unwrap();
                let versions = Arc::new(AtomicUsize::new(0));
                let pages = Arc::new(AtomicUsize::new(0));
                let requests = versions.clone();
                let downloads = pages.clone();
                let client = Client::with_fixture(move |endpoint, _| {
                    if endpoint == "/version/" {
                        let version = match requests.fetch_add(1, Ordering::Relaxed) {
                            0 => initial,
                            1 => final_version,
                            _ => unreachable!(),
                        };
                        return version
                            .map(|value| json!(value).to_string().into_bytes())
                            .ok_or_else(|| invalid("version unavailable"));
                    }
                    downloads.fetch_add(1, Ordering::Relaxed);
                    Ok(br#"{"total":1,"limit":1,"skip":0,"data":[{"id":1}]}"#.to_vec())
                });
                let dataset = Dataset {
                    selection: Selection::from([("items".into(), Filters::new())]),
                    pretty: false,
                };
                let result = fetch_with_options(
                    &client,
                    work.path(),
                    &dataset,
                    AcquisitionOptions {
                        require_version,
                        replace: false,
                    },
                )
                .await;
                let success = if require_version { strict } else { permissive };
                assert_eq!(result.is_ok(), success, "{result:?}");
                assert_eq!(work.path().join(MANIFEST_FILE).exists(), success);
                let skipped = require_version && initial.is_none();
                assert_eq!(pages.load(Ordering::Relaxed), usize::from(!skipped));
                assert_eq!(
                    versions.load(Ordering::Relaxed),
                    if skipped { 1 } else { 2 }
                );
                if let Ok(manifest) = result {
                    assert_eq!(manifest.game_version.as_deref(), initial);
                }
            }
        }
    }

    #[tokio::test]
    async fn coverage_checks_precede_network_and_failed_replacement_preserves_export() {
        let work = tempfile::tempdir().unwrap();
        let phase = Arc::new(AtomicUsize::new(0));
        let state = phase.clone();
        let client = Client::with_fixture(move |endpoint, _| {
            assert_ne!(
                state.load(Ordering::Relaxed),
                1,
                "coverage rejection must precede HTTP"
            );
            if endpoint == "/version/" {
                return Ok(br#""A""#.to_vec());
            }
            if state.load(Ordering::Relaxed) == 2 {
                return Err(invalid("simulated acquisition failure"));
            }
            Ok(br#"{"total":1,"limit":1,"skip":0,"data":[{"id":1}]}"#.to_vec())
        });
        let path = work.path();
        let mut dataset = Dataset {
            selection: Selection::from([("items".into(), Filters::new())]),
            pretty: false,
        };
        fetch(&client, path, &dataset).await.unwrap();
        dataset.selection.insert("effects".into(), Filters::new());
        fetch(&client, path, &dataset).await.unwrap();
        let original = fs::read(path.join(MANIFEST_FILE)).unwrap();
        let filters = |id: &str| Filters::from([("typeId".into(), vec![id.into()])]);
        dataset.selection.insert("items".into(), filters("78"));
        phase.store(1, Ordering::Relaxed);
        assert!(matches!(
            fetch(&client, path, &dataset).await,
            Err(Error::Replacement(_))
        ));
        phase.store(2, Ordering::Relaxed);
        let options = AcquisitionOptions {
            replace: true,
            require_version: true,
        };
        assert!(
            fetch_with_options(&client, path, &dataset, options)
                .await
                .is_err()
        );
        assert_eq!(fs::read(path.join(MANIFEST_FILE)).unwrap(), original);
        validate(path).unwrap();
        phase.store(0, Ordering::Relaxed);
        fetch_with_options(&client, path, &dataset, options)
            .await
            .unwrap();
        update(&client, path, None, true).await.unwrap();
        assert_eq!(
            validate(path).unwrap().collections["items"].filters,
            filters("78")
        );
        dataset.selection.insert("items".into(), filters("79"));
        phase.store(1, Ordering::Relaxed);
        assert!(matches!(
            fetch(&client, path, &dataset).await,
            Err(Error::Replacement(_))
        ));
        dataset.selection.insert("items".into(), Filters::new());
        phase.store(0, Ordering::Relaxed);
        fetch(&client, path, &dataset).await.unwrap();
    }

    #[tokio::test]
    async fn acquire_update_and_check_with_synthetic_responses() {
        let work = tempfile::tempdir().unwrap();
        let phase = Arc::new(AtomicUsize::new(0));
        let state = phase.clone();
        let client = Client::with_fixture(move |endpoint, query| {
            let version = state.load(Ordering::Relaxed);
            if endpoint == "/version/" {
                return Ok(json!({"version": format!("fixture-{version}")})
                    .to_string()
                    .into_bytes());
            }
            let collection = COLLECTIONS.iter().find(|c| c.endpoint == endpoint).unwrap();
            let skip: usize = query
                .iter()
                .find(|(key, _)| key == "$skip")
                .unwrap()
                .1
                .parse()
                .unwrap();
            assert!(query.contains(&(format!("$sort[{}]", collection.id_field), "1".into())));
            if version == 2 && collection.name == "items" {
                state.store(3, Ordering::Relaxed);
            }
            let record = format!(
                r#"{{"{}":{},"unknown":[null,[1,-7],{{"en":"Test"}}],"n":1.2345678901234567890123456789e-27}}"#,
                collection.id_field,
                skip + 1
            );
            Ok(format!(r#"{{"total":2,"skip":{skip},"limit":1,"data":[{record}]}}"#).into_bytes())
        });
        let dataset = Dataset {
            selection: COLLECTIONS
                .iter()
                .map(|c| (c.name.into(), Filters::new()))
                .collect(),
            pretty: true,
        };
        let manifest = fetch(&client, work.path(), &dataset).await.unwrap();
        assert_eq!(manifest.collections.len(), COLLECTIONS.len());
        assert!(manifest.collections.values().all(|entry| entry.count == 2));
        let items = work.path().join("items.json");
        assert!(
            fs::read_to_string(&items)
                .unwrap()
                .contains("1.2345678901234567890123456789e-27")
        );
        assert_eq!(
            check(&client, Some(&manifest)).await.status,
            CheckStatus::Current
        );
        assert!(
            !update(&client, work.path(), None, false)
                .await
                .unwrap()
                .updated
        );
        fs::remove_file(items).unwrap();
        assert_eq!(
            update(&client, work.path(), None, false)
                .await
                .unwrap()
                .reason,
            "invalid_local_data"
        );
        phase.store(1, Ordering::Relaxed);
        assert_eq!(
            check(&client, Some(&manifest)).await.status,
            CheckStatus::Different
        );
        assert_eq!(
            update(&client, work.path(), None, false)
                .await
                .unwrap()
                .reason,
            "version_changed"
        );
        phase.store(2, Ordering::Relaxed);
        let original = fs::read(work.path().join(MANIFEST_FILE)).unwrap();
        let result = update(&client, work.path(), None, true).await;
        assert!(result.unwrap_err().to_string().contains("version changed"));
        assert_eq!(fs::read(work.path().join(MANIFEST_FILE)).unwrap(), original);
    }
}
