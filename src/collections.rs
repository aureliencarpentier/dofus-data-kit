//! Registry of collection contracts and safe query filters.
use std::collections::BTreeMap;

use serde::Serialize;

use crate::{Result, invalid};

/// A Feathers-style collection sorted by its unique scalar identifier.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Collection {
    pub name: &'static str,
    pub endpoint: &'static str,
    pub description: &'static str,
    pub id_field: &'static str,
}

macro_rules! collection {
    ($name:literal, $description:literal, $key:literal) => {
        Collection {
            name: $name,
            endpoint: concat!("/", $name),
            description: $description,
            id_field: $key,
        }
    };
}

/// Collections understood by this version of the fetcher.
pub const COLLECTIONS: &[Collection] = &[
    collection!(
        "items",
        "Items, including equipment, resources and runes",
        "id"
    ),
    collection!("item-sets", "Equipment sets", "id"),
    collection!("item-types", "Item types", "id"),
    collection!("item-super-types", "Item super types", "id"),
    collection!("characteristics", "Characteristics", "id"),
    collection!("effects", "Effect definitions", "id"),
    collection!("breeds", "Character classes", "id"),
    collection!("spells", "Spell definitions", "id"),
    collection!("spell-levels", "Spell ranks and casting rules", "id"),
    collection!("spell-variants", "Class spell and variant groups", "id"),
    collection!("recipes", "Crafting recipes", "resultId"),
];

/// Look up a public collection name.
pub fn collection(name: &str) -> Result<&'static Collection> {
    COLLECTIONS
        .iter()
        .find(|c| c.name == name)
        .ok_or_else(|| invalid(format!("unknown collection {name:?}; run 'dofusdk list'")))
}

/// Query keys and their literal string values. Repeated values require an array key.
pub type Filters = BTreeMap<String, Vec<String>>;

/// Selected collection names and filters. An empty filter map selects all records.
pub type Selection = BTreeMap<String, Filters>;

/// Verify a filter set before it reaches the query encoder.
pub fn validate_filters(filters: &Filters) -> Result<()> {
    for (key, values) in filters {
        let field_end = key.find('[').unwrap_or(key.len());
        let field = &key[..field_end];
        let op = &key[field_end..];
        let scalar = matches!(
            op,
            "" | "[$eq]" | "[$ne]" | "[$gt]" | "[$gte]" | "[$lt]" | "[$lte]"
        );
        let array = matches!(op, "[$in][]" | "[$nin][]");
        if field.split('.').any(|part| {
            let mut chars = part.bytes();
            !chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
                || !chars.all(|c| c.is_ascii_alphanumeric() || c == b'_')
                || matches!(part, "__proto__" | "constructor" | "prototype")
        }) || !(scalar || array)
            || values.is_empty()
            || (scalar && values.len() != 1)
        {
            return Err(invalid(format!(
                "invalid filter {key:?}; use field=value or a supported field operator"
            )));
        }
    }
    // Query parsers can merge a scalar and subkeys into one expression.
    for key in filters.keys() {
        let field = key.split('[').next().unwrap_or(key);
        if field != key && filters.contains_key(field) {
            return Err(invalid(format!(
                "cannot combine {field:?} with operators on the same field"
            )));
        }
    }
    Ok(())
}

/// Parse repeated CLI expressions, splitting only on their first equals sign.
pub fn parse_filters(expressions: &[String]) -> Result<Filters> {
    let mut filters = Filters::new();
    for expression in expressions {
        let (key, value) = expression.split_once('=').ok_or_else(|| {
            invalid(format!(
                "filter {expression:?} must have the form key=value"
            ))
        })?;
        filters.entry(key.into()).or_default().push(value.into());
    }
    validate_filters(&filters)?;
    Ok(filters)
}
