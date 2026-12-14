use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use dofusdb_fetcher::Filters;
use serde::Deserialize;
use toml::Spanned;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub api: Api,
    pub dataset: DatasetConfig,
    pub output: Output,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Api {
    pub base_url: Option<String>,
    pub timeout_seconds: Option<Spanned<i64>>,
    pub max_retries: Option<Spanned<i64>>,
    pub concurrency: Option<Spanned<i64>>,
    pub delay_ms: Option<Spanned<i64>>,
}

impl Api {
    pub fn apply(&self, mut options: dofusdb_fetcher::ApiOptions) -> dofusdb_fetcher::ApiOptions {
        use std::time::Duration;
        options.base_url = self.base_url.clone().unwrap_or(options.base_url);
        options.timeout = self
            .timeout_seconds
            .as_ref()
            .and_then(|value| u64::try_from(*value.get_ref()).ok())
            .map_or(options.timeout, Duration::from_secs);
        options.max_retries = self
            .max_retries
            .as_ref()
            .and_then(|value| u32::try_from(*value.get_ref()).ok())
            .unwrap_or(options.max_retries);
        options.concurrency = self
            .concurrency
            .as_ref()
            .and_then(|value| usize::try_from(*value.get_ref()).ok())
            .unwrap_or(options.concurrency);
        options.delay = self
            .delay_ms
            .as_ref()
            .and_then(|value| u64::try_from(*value.get_ref()).ok())
            .map_or(options.delay, Duration::from_millis);
        options
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DatasetConfig {
    pub collections: Option<Vec<String>>,
    pub require_version: Option<bool>,
    pub filters: Option<BTreeMap<String, Filters>>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Output {
    pub directory: Option<PathBuf>,
    pub pretty: Option<bool>,
}

pub fn load(explicit: Option<&Path>) -> Result<Config, String> {
    let path = explicit.unwrap_or_else(|| Path::new("dofusdb.toml"));
    let input = match fs::read_to_string(path) {
        Ok(input) => input,
        Err(error) if explicit.is_none() && error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Config::default());
        }
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    let config = parse(&input).map_err(|error| format!("{}: {error}", path.display()))?;
    verify(&config, &input).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(config)
}

fn verify(config: &Config, input: &str) -> Result<(), String> {
    use dofusdb_fetcher::collections::{collection, validate_filters};
    if let Some(names) = &config.dataset.collections {
        if names.is_empty() {
            return Err("dataset.collections must select at least one collection".into());
        }
        let mut unique = BTreeSet::new();
        for name in names {
            collection(name).map_err(|error| error.to_string())?;
            if !unique.insert(name) {
                return Err(format!("duplicate collection {name:?}"));
            }
        }
    }
    for (name, filters) in config.dataset.filters.iter().flatten() {
        collection(name).map_err(|error| error.to_string())?;
        validate_filters(filters).map_err(|error| error.to_string())?;
        if config
            .dataset
            .collections
            .as_ref()
            .is_some_and(|names| !names.contains(name))
        {
            return Err(format!(
                "filters for {name:?} require it in dataset.collections"
            ));
        }
    }
    if config
        .output
        .directory
        .as_ref()
        .is_some_and(|path| path.as_os_str().is_empty())
    {
        return Err("output.directory must not be empty".into());
    }
    for (key, value, min, max) in [
        ("concurrency", config.api.concurrency.as_ref(), 1, 64),
        ("max_retries", config.api.max_retries.as_ref(), 0, 20),
        (
            "timeout_seconds",
            config.api.timeout_seconds.as_ref(),
            1,
            86_400,
        ),
        ("delay_ms", config.api.delay_ms.as_ref(), 0, 86_400_000),
    ] {
        if let Some(value) = value
            && !(min..=max).contains(value.get_ref())
        {
            let prefix = &input[..value.span().start];
            let line = prefix.split('\n').count();
            let column = prefix
                .rsplit('\n')
                .next()
                .unwrap_or_default()
                .chars()
                .count()
                + 1;
            return Err(format!(
                "line {line}, column {column}: api.{key} must be an integer between {min} and {max} (received {})",
                value.get_ref()
            ));
        }
    }
    config
        .api
        .apply(dofusdb_fetcher::ApiOptions::default())
        .validate()
        .map_err(|error| error.to_string())
}

fn parse(input: &str) -> Result<Config, String> {
    toml::from_str(input).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configuration_file_errors_and_portable_paths() {
        let work = tempfile::tempdir().unwrap();
        let path = work.path().join("custom.toml");
        assert!(load(Some(&path)).err().unwrap().contains("custom.toml"));
        fs::write(&path, "").unwrap();
        assert!(load(Some(&path)).unwrap().dataset.collections.is_none());
        fs::write(
            &path,
            r#"
[dataset]
collections = [
  "items",
  "recipes",
]
[output]
directory = 'C:\Données du jeu\Exports'
"#,
        )
        .unwrap();
        assert_eq!(
            load(Some(&path)).unwrap().output.directory.unwrap(),
            Path::new(r"C:\Données du jeu\Exports")
        );
        for (input, field, value) in [
            ("[api]\nconcurrency=-1", "api.concurrency", "-1"),
            ("[api]\nconcurrency=0", "api.concurrency", "0"),
            ("[api]\nconcurrency=65", "api.concurrency", "65"),
            ("[api]\ntimeout_seconds=0", "api.timeout_seconds", "0"),
            (
                "[dataset]\ncollections=['missing']",
                "collection",
                "missing",
            ),
        ] {
            fs::write(&path, input).unwrap();
            let error = load(Some(&path)).err().unwrap();
            for detail in ["custom.toml", field, value] {
                assert!(error.contains(detail), "{error}");
            }
        }
        fs::write(&path, "[api]\nconcurrency = @").unwrap();
        assert!(load(Some(&path)).err().unwrap().contains("line 2, column"));
    }

    #[test]
    fn configuration_forms_and_errors() {
        let config = parse(include_str!("../../examples/dofusdb.toml")).unwrap();
        verify(&config, include_str!("../../examples/dofusdb.toml")).unwrap();
        assert_eq!(
            config.api.delay_ms.as_ref().map(Spanned::get_ref),
            Some(&150)
        );
        assert_eq!(config.output.directory, Some("./data".into()));
        let config =
            parse("[dataset.filters.items]\n 'typeId[$in][]' = ['1', '2'] # literal\n").unwrap();
        assert_eq!(
            config.dataset.filters.unwrap()["items"]["typeId[$in][]"],
            ["1", "2"]
        );
        for input in [
            "[api]\nconcurrency=2\nconcurrency=3",
            "[api]\nwrong=2",
            "[api]\ndelay_ms=01",
            "[output]\npretty=Maybe",
            "[dataset]\ncollections=[\"items\"",
        ] {
            assert!(parse(input).is_err(), "{input}");
        }
    }
}
