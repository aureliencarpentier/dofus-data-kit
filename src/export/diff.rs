use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use serde::Serialize;
use serde_json::{Value, value::RawValue};

use super::{
    manifest::{validate_unlocked, visit_records},
    transaction::{acquire_reader, finish_read},
};
use crate::{
    Filters, Result,
    collections::collection,
    json::{equal, identity},
    json_error,
};

/// Changes to one collection present in both datasets.
#[derive(Debug, Default, Serialize)]
pub struct CollectionDiff {
    pub added: usize,
    pub removed: usize,
    pub modified: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ids: Option<ChangedIds>,
}

/// Identifiers for the differences in a collection. String and numeric IDs remain distinct.
#[derive(Debug, Default, Serialize)]
pub struct ChangedIds {
    pub added: Vec<Value>,
    pub removed: Vec<Value>,
    pub modified: Vec<Value>,
}

/// Coverage on each side. Missing collections are represented by `None`.
#[derive(Debug, Serialize)]
pub struct Coverage {
    pub old_filters: Option<Filters>,
    pub new_filters: Option<Filters>,
}

/// A semantic comparison of two validated datasets.
#[derive(Debug, Serialize)]
pub struct DatasetDiff {
    pub old_version: Option<String>,
    pub new_version: Option<String>,
    pub source_changed: bool,
    pub coverage_changes: BTreeMap<String, Coverage>,
    pub collections: BTreeMap<String, CollectionDiff>,
}

/// Compare records by collection ID. Object key order and numeric spelling are ignored.
/// Comparisons across different filters describe the exported rows, with coverage reported
/// separately so a consumer can distinguish coverage changes from content changes.
pub fn compare(old: &Path, new: &Path, detailed: bool) -> Result<DatasetDiff> {
    let old_lock = acquire_reader(old)?;
    let new_lock = acquire_reader(new)?;
    let left = validate_unlocked(old)?;
    let right = validate_unlocked(new)?;
    let union: BTreeSet<_> = left
        .collections
        .keys()
        .chain(right.collections.keys())
        .collect();
    let mut coverage_changes = BTreeMap::new();
    let mut collections = BTreeMap::new();
    for name in union {
        let a = left.collections.get(name);
        let b = right.collections.get(name);
        let old_filters = a.map(|entry| entry.filters.clone());
        let new_filters = b.map(|entry| entry.filters.clone());
        if old_filters != new_filters {
            coverage_changes.insert(
                name.clone(),
                Coverage {
                    old_filters,
                    new_filters,
                },
            );
        }
        if let (Some(a), Some(b)) = (a, b) {
            let key = collection(name)?.id_field;
            let mut rows = BTreeMap::<String, Box<RawValue>>::new();
            visit_records(&old.join(&a.file), |record| {
                rows.insert(identity(&record, key)?, record);
                Ok(())
            })?;
            let mut changes = CollectionDiff {
                ids: detailed.then(ChangedIds::default),
                ..Default::default()
            };
            visit_records(&new.join(&b.file), |record| {
                let id = identity(&record, key)?;
                match rows.remove(&id) {
                    None => {
                        changes.added += 1;
                        if let Some(ids) = &mut changes.ids {
                            ids.added.push(id_value(&id)?);
                        }
                    }
                    Some(previous) if !equal(&previous, &record)? => {
                        changes.modified += 1;
                        if let Some(ids) = &mut changes.ids {
                            ids.modified.push(id_value(&id)?);
                        }
                    }
                    Some(_) => {}
                }
                Ok(())
            })?;
            changes.removed = rows.len();
            if let Some(ids) = &mut changes.ids {
                ids.removed = rows.keys().map(|id| id_value(id)).collect::<Result<_>>()?;
            }
            collections.insert(name.clone(), changes);
        }
    }
    finish_read(old, old_lock)?;
    finish_read(new, new_lock)?;
    Ok(DatasetDiff {
        old_version: left.game_version,
        new_version: right.game_version,
        source_changed: left.source.base_url != right.source.base_url,
        coverage_changes,
        collections,
    })
}

fn id_value(id: &str) -> Result<Value> {
    serde_json::from_str(id).map_err(|error| json_error("record identifier", error))
}
