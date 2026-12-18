use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{BufReader, BufWriter, Read, Write},
    path::Path,
};

use chrono::{SecondsFormat, Utc};
use ring::digest::{Context, SHA256};
use serde::{
    Deserialize, Serialize,
    de::{SeqAccess, Visitor},
};
use serde_json::value::RawValue;

use super::transaction::{acquire_reader, finish_read};
use crate::{
    At, Filters, Result,
    collections::{collection, validate_filters},
    invalid,
    json::identity,
    json_error,
};

/// Version of the on-disk export contract.
pub const SCHEMA_VERSION: u32 = 1;
/// Filename of the root export manifest.
pub const MANIFEST_FILE: &str = "manifest.json";
// Schema 1 consumers such as Brisouf match this identifier exactly.
const GENERATOR_NAME: &str = "dofusdb-fetcher";

/// Provenance, coverage and checksums for a published dataset.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Manifest {
    pub schema_version: u32,
    pub generator: Generator,
    pub source: Source,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub game_version: Option<String>,
    pub fetched_at: String,
    #[serde(default)]
    pub pretty: bool,
    pub collections: BTreeMap<String, CollectionEntry>,
}

/// Name and version of the software that produced an export.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Generator {
    pub name: String,
    pub version: String,
}

/// API origin of the records.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Source {
    pub name: String,
    pub base_url: String,
}

/// File, coverage and integrity metadata for one collection.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CollectionEntry {
    pub file: String,
    pub endpoint: String,
    pub count: usize,
    pub size_bytes: u64,
    pub sha256: String,
    pub filters: Filters,
}

impl Manifest {
    pub(super) fn new(
        base_url: &str,
        game_version: Option<String>,
        pretty: bool,
        collections: BTreeMap<String, CollectionEntry>,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            generator: Generator {
                name: GENERATOR_NAME.into(),
                version: env!("CARGO_PKG_VERSION").into(),
            },
            source: Source {
                name: "dofusdb".into(),
                base_url: base_url.into(),
            },
            game_version,
            fetched_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            pretty,
            collections,
        }
    }
}

/// Read and check manifest metadata without accessing the network or collection files.
pub fn read_manifest(directory: &Path) -> Result<Option<Manifest>> {
    let lock = acquire_reader(directory)?;
    let manifest = load_manifest(directory)?;
    finish_read(directory, lock)?;
    Ok(manifest)
}

/// Verify an export's metadata, JSON record structure, unique IDs and exact file checksums.
pub fn validate(directory: &Path) -> Result<Manifest> {
    let lock = acquire_reader(directory)?;
    let manifest = validate_unlocked(directory)?;
    finish_read(directory, lock)?;
    Ok(manifest)
}

pub(super) fn load_manifest(directory: &Path) -> Result<Option<Manifest>> {
    let path = directory.join(MANIFEST_FILE);
    if !file_exists(&path)? {
        return Ok(None);
    }
    let mut input = BufReader::new(File::open(&path).at("open", &path)?);
    // Inspect the schema separately so newer formats receive an actionable error
    // even if fields changed type or disappeared.
    let bytes = {
        let mut bytes = Vec::new();
        input.read_to_end(&mut bytes).at("read", &path)?;
        bytes
    };
    #[derive(Deserialize)]
    struct Header {
        schema_version: u32,
    }
    let header: Header = serde_json::from_slice(&bytes)
        .map_err(|error| json_error(path.display().to_string(), error))?;
    if header.schema_version != SCHEMA_VERSION {
        return Err(invalid(format!(
            "unsupported manifest schema {}; this version supports schema {SCHEMA_VERSION}",
            header.schema_version
        )));
    }
    let manifest: Manifest = serde_json::from_slice(&bytes)
        .map_err(|error| json_error(path.display().to_string(), error))?;
    validate_metadata(&manifest)?;
    Ok(Some(manifest))
}

fn validate_metadata(manifest: &Manifest) -> Result<()> {
    let version = manifest.generator.version.trim();
    let source = reqwest::Url::parse(&manifest.source.base_url).ok();
    let valid_source = source.is_some_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    });
    if manifest.generator.name != GENERATOR_NAME
        || version.is_empty()
        || manifest.source.name != "dofusdb"
        || !valid_source
        || manifest
            .game_version
            .as_ref()
            .is_some_and(|version| version.trim().is_empty())
        || chrono::DateTime::parse_from_rfc3339(&manifest.fetched_at)
            .map_or(true, |date| date.offset().local_minus_utc() != 0)
        || manifest.collections.is_empty()
    {
        return Err(invalid(
            "invalid manifest generator, source, timestamp, game version or collection selection",
        ));
    }
    for (name, entry) in &manifest.collections {
        let collection = collection(name)?;
        if entry.file != format!("{name}.json")
            || entry.endpoint != collection.endpoint
            || entry.sha256.len() != 64
            || !entry
                .sha256
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return Err(invalid(format!(
                "invalid manifest file, endpoint or SHA-256 for {name}"
            )));
        }
        validate_filters(&entry.filters)?;
    }
    Ok(())
}

pub(super) fn write_manifest(directory: &Path, manifest: &Manifest) -> Result<()> {
    let path = directory.join(MANIFEST_FILE);
    let mut output = BufWriter::new(File::create(&path).at("create", &path)?);
    serde_json::to_writer_pretty(&mut output, manifest)
        .map_err(|error| json_error(path.display().to_string(), error))?;
    output.write_all(b"\n").at("write", &path)?;
    output.flush().at("flush", &path)?;
    output.get_ref().sync_all().at("sync", &path)
}

pub(super) fn validate_unlocked(directory: &Path) -> Result<Manifest> {
    let manifest = load_manifest(directory)?
        .ok_or_else(|| invalid(format!("no manifest found in {}", directory.display())))?;
    for (name, entry) in &manifest.collections {
        let path = directory.join(&entry.file);
        if !file_exists(&path)? {
            return Err(invalid(format!(
                "missing collection file {}",
                path.display()
            )));
        }
        let (size, sha256) = file_info(&path)?;
        if size != entry.size_bytes || sha256 != entry.sha256 {
            return Err(invalid(format!(
                "file size or SHA-256 mismatch for {}",
                path.display()
            )));
        }
        let mut ids = HashSet::new();
        let key = collection(name)?.id_field;
        let count = visit_records(&path, |record| {
            let id = identity(&record, key)?;
            if !ids.insert(id.clone()) {
                return Err(invalid(format!(
                    "duplicate identifier {id} in {}",
                    path.display()
                )));
            }
            Ok(())
        })?;
        if count != entry.count {
            return Err(invalid(format!(
                "count mismatch for {}: manifest={}, file={count}",
                path.display(),
                entry.count
            )));
        }
    }
    Ok(manifest)
}

pub(super) fn file_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err(invalid(format!(
            "expected a regular file at {}",
            path.display()
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).at("inspect", path),
    }
}

pub(super) fn file_info(path: &Path) -> Result<(u64, String)> {
    let mut input = File::open(path).at("open", path)?;
    let mut hash = Context::new(&SHA256);
    let mut bytes = [0; 32 * 1024];
    let mut size = 0;
    loop {
        let count = input.read(&mut bytes).at("read", path)?;
        if count == 0 {
            break;
        }
        size += count as u64;
        hash.update(&bytes[..count]);
    }
    let sha256 = hash
        .finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok((size, sha256))
}

pub(super) fn visit_records(
    path: &Path,
    visit: impl FnMut(Box<RawValue>) -> Result<()>,
) -> Result<usize> {
    struct Records<F>(F);
    impl<'de, F: FnMut(Box<RawValue>) -> Result<()>> Visitor<'de> for Records<F> {
        type Value = usize;
        fn expecting(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
            out.write_str("an array of JSON records")
        }
        fn visit_seq<A: SeqAccess<'de>>(
            mut self,
            mut input: A,
        ) -> std::result::Result<usize, A::Error> {
            let mut count = 0;
            while let Some(record) = input.next_element()? {
                (self.0)(record).map_err(serde::de::Error::custom)?;
                count += 1;
            }
            Ok(count)
        }
    }
    use serde::de::Deserializer as _;
    let mut input =
        serde_json::Deserializer::from_reader(BufReader::new(File::open(path).at("open", path)?));
    let err = |error| json_error(path.display().to_string(), error);
    let count = input.deserialize_seq(Records(visit)).map_err(err)?;
    input.end().map_err(err)?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn metadata(path: &Path) -> Manifest {
        let file = path.join("items.json");
        fs::write(&file, "[{\"id\":1}]\n").unwrap();
        let (size_bytes, sha256) = file_info(&file).unwrap();
        Manifest::new(
            "https://api.dofusdb.fr",
            None,
            false,
            BTreeMap::from([(
                "items".into(),
                CollectionEntry {
                    file: "items.json".into(),
                    endpoint: "/items".into(),
                    count: 1,
                    size_bytes,
                    sha256,
                    filters: Filters::new(),
                },
            )]),
        )
    }

    #[test]
    fn generated_manifest_and_legacy_example_satisfy_schema_one() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let manifest = metadata(path);
        write_manifest(path, &manifest).unwrap();
        let schema: Value =
            serde_json::from_str(include_str!("../../schemas/manifest.schema.json")).unwrap();
        let validator = jsonschema::options()
            .should_validate_formats(true)
            .build(&schema)
            .unwrap();
        let generated: Value =
            serde_json::from_slice(&fs::read(path.join(MANIFEST_FILE)).unwrap()).unwrap();
        validator.validate(&generated).unwrap();
        let example = include_str!("../../docs/export-format.md")
            .split("\x60\x60\x60json\n")
            .nth(1)
            .unwrap()
            .split("\x60\x60\x60")
            .next()
            .unwrap();
        let legacy: Value = serde_json::from_str(example).unwrap();
        validator.validate(&legacy).unwrap();

        for (field, invalid) in [
            ("/schema_version", json!(2)),
            ("/collections/items/file", json!("../items.json")),
            ("/collections/items/endpoint", json!("/effects")),
            ("/collections/items/filters", json!({"$skip":["1"]})),
            ("/collections/items/sha256", json!("bad")),
        ] {
            let mut value = generated.clone();
            *value.pointer_mut(field).unwrap() = invalid;
            assert!(!validator.is_valid(&value), "{field}");
            fs::write(path.join(MANIFEST_FILE), value.to_string()).unwrap();
            assert!(load_manifest(path).is_err(), "{field}");
        }
        let mut missing = generated;
        missing.as_object_mut().unwrap().remove("game_version");
        fs::write(path.join(MANIFEST_FILE), missing.to_string()).unwrap();
        assert!(!validator.is_valid(&missing));
        assert!(load_manifest(path).is_err());
    }

    #[test]
    fn validation_reports_invalid_files_and_counts() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let items = path.join("items.json");
        let mut manifest = metadata(path);
        write_manifest(path, &manifest).unwrap();
        fs::remove_file(&items).unwrap();
        assert!(
            validate(path)
                .unwrap_err()
                .to_string()
                .contains("missing collection")
        );
        fs::write(&items, "[").unwrap();
        assert!(
            validate(path)
                .unwrap_err()
                .to_string()
                .contains("SHA-256 mismatch")
        );
        for (records, diagnostic) in [
            ("[", "invalid JSON"),
            ("[{\"id\":1},{\"id\":1}]", "duplicate identifier"),
            ("[]", "count mismatch"),
        ] {
            fs::write(&items, records).unwrap();
            let entry = manifest.collections.get_mut("items").unwrap();
            (entry.size_bytes, entry.sha256) = file_info(&items).unwrap();
            write_manifest(path, &manifest).unwrap();
            assert!(validate(path).unwrap_err().to_string().contains(diagnostic));
        }
    }
}
