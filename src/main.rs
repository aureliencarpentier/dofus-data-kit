#[path = "cli/config.rs"]
mod config;
#[path = "cli/interrupt.rs"]
mod interrupt;

use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
    sync::Mutex,
    time::{Duration, Instant},
};

use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand, error::ErrorKind};
use dofusdb_fetcher::{
    ApiOptions, COLLECTIONS, Client, Event, Selection,
    collections::{collection, parse_filters},
    export::{self, AcquisitionOptions, CheckStatus, Dataset, Manifest},
};
use serde::Serialize;

#[derive(Debug, Parser)]
#[command(
    name = "dofusdb",
    version,
    about = "Download, verify and compare lossless DofusDB exports"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
    #[arg(
        long,
        global = true,
        value_name = "FILE",
        help = "TOML config (default: ./dofusdb.toml if present)"
    )]
    config: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        value_name = "DIR",
        help = "Dataset directory (default: ./dofusdb-data)"
    )]
    out: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        value_name = "URL",
        help = "API base URL (default: https://api.dofusdb.fr)"
    )]
    base_url: Option<String>,
    #[arg(long, global = true, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..=86400), help = "HTTP request timeout (default: 30, range: 1–86400)")]
    timeout: Option<u64>,
    #[arg(long, global = true, value_name = "COUNT", value_parser = clap::value_parser!(u32).range(0..=20), help = "Retries per request (default: 5, max: 20)")]
    retries: Option<u32>,
    #[arg(
        long,
        global = true,
        value_name = "COUNT",
        help = "Maximum concurrent requests (default: 2, range: 1–64)"
    )]
    concurrency: Option<usize>,
    #[arg(long, global = true, value_name = "MS", value_parser = clap::value_parser!(u64).range(0..=86400000), help = "Minimum interval between request starts (default: 150 ms, max: 86400000)")]
    delay: Option<u64>,
    #[arg(long, global = true, help = "Write JSON to stdout")]
    json: bool,
    #[arg(
        long,
        global = true,
        conflicts_with = "verbose",
        help = "Hide progress and warnings"
    )]
    quiet: bool,
    #[arg(long, global = true, help = "Log every page and retry to stderr")]
    verbose: bool,
    #[arg(
        long,
        global = true,
        help = "Disable colored diagnostics (also honors NO_COLOR)"
    )]
    no_color: bool,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show the game version reported by the API
    Version,
    /// List supported collections
    List,
    /// Download a new dataset
    Fetch {
        #[command(flatten)]
        select: Select,
    },
    /// Compare local and remote game versions without downloading collections
    Check,
    /// Refresh an existing dataset when necessary
    Update {
        #[command(flatten)]
        select: Select,
        #[arg(long, help = "Download even when the game version is unchanged")]
        force: bool,
    },
    /// Verify a dataset offline
    Validate { directory: Option<PathBuf> },
    /// Compare two datasets offline
    Diff {
        old: PathBuf,
        new: PathBuf,
        #[arg(long, help = "Include the changed record identifiers")]
        detailed: bool,
    },
}

#[derive(Debug, Args)]
struct Select {
    #[arg(value_name = "COLLECTION", conflicts_with = "all")]
    collections: Vec<String>,
    #[arg(
        long,
        help = "Allow removal of collections or changes to filtered coverage"
    )]
    replace: bool,
    #[arg(
        long,
        conflicts_with = "no_require_version",
        help = "Require a known, unchanged game version"
    )]
    require_version: bool,
    #[arg(long, help = "Allow unknown initial game version (overrides TOML)")]
    no_require_version: bool,

    #[arg(
        long,
        conflicts_with = "filter",
        help = "Select every supported collection"
    )]
    all: bool,
    #[arg(
        long = "filter",
        value_name = "KEY=VALUE",
        help = "Apply a filter to a single selected collection (repeatable)"
    )]
    filter: Vec<String>,
    #[arg(
        long,
        conflicts_with = "compact",
        help = "Indent exported collection files"
    )]
    pretty: bool,
    #[arg(
        long,
        help = "Write compact collection files (default for new datasets)"
    )]
    compact: bool,
}

impl Select {
    fn acquisition_options(&self, config: &config::Config) -> AcquisitionOptions {
        AcquisitionOptions {
            replace: self.replace,
            require_version: !self.no_require_version
                && (self.require_version || config.dataset.require_version.unwrap_or_default()),
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let raw: Vec<_> = std::env::args_os().collect();
    let flags = || raw.iter().take_while(|arg| *arg != "--");
    let json = flags().any(|arg| arg == "--json");
    let no_color =
        json || flags().any(|arg| arg == "--no-color") || std::env::var_os("NO_COLOR").is_some();
    let mut command = Cli::command();
    if no_color {
        command = command.color(clap::ColorChoice::Never);
    }
    let args = match command
        .try_get_matches_from(&raw)
        .and_then(|matches| Cli::from_arg_matches(&matches))
    {
        Ok(args) => args,
        Err(error) => {
            if json {
                let (code, value) = match error.kind() {
                    ErrorKind::DisplayHelp => (0, serde_json::json!({"help": error.to_string()})),
                    ErrorKind::DisplayVersion => (
                        0,
                        serde_json::json!({"software_version": env!("CARGO_PKG_VERSION")}),
                    ),
                    _ => (
                        2,
                        serde_json::json!({"error": error.to_string(), "exit_code": 2, "error_kind": "arguments"}),
                    ),
                };
                return ExitCode::from(if print_json(&value).is_ok() { code } else { 1 });
            }
            let _ = error.print();
            return ExitCode::from(error.exit_code() as u8);
        }
    };

    let result = if let Err(error) = interrupt::install() {
        Err(Failure {
            code: 1,
            kind: "signal_handler",
            message: error,
        })
    } else {
        tokio::select! {
            biased;
            () = interrupt::wait() => Err(Failure { code: 130, kind: "interrupted", message: "interrupted".into() }),
            result = run(&args) => result,
        }
    };
    match result {
        Ok(code) => code.into(),
        Err(error) => {
            if args.json {
                let _ = print_json(
                    &serde_json::json!({"error": error.message, "exit_code": error.code, "error_kind": error.kind}),
                );
            } else {
                eprintln!("Error: {}", error.message);
            }
            error.code.into()
        }
    }
}

struct Failure {
    code: u8,
    kind: &'static str,
    message: String,
}

impl From<dofusdb_fetcher::Error> for Failure {
    fn from(error: dofusdb_fetcher::Error) -> Self {
        Self {
            code: 1,
            kind: error.kind(),
            message: error.to_string(),
        }
    }
}

fn usage(message: impl Into<String>) -> Failure {
    Failure {
        code: 2,
        kind: "arguments",
        message: message.into(),
    }
}

async fn run(args: &Cli) -> Result<u8, Failure> {
    let config = config::load(args.config.as_deref()).map_err(|message| Failure {
        kind: "configuration",
        ..usage(message)
    })?;
    let directory = args
        .out
        .as_ref()
        .or(config.output.directory.as_ref())
        .cloned()
        .unwrap_or_else(|| "./dofusdb-data".into());
    let start = Instant::now();
    match &args.command {
        Command::List => {
            if args.json {
                print_json(COLLECTIONS)?;
            } else {
                for entry in COLLECTIONS {
                    println!("{:<18} {}", entry.name, entry.description);
                }
            }
        }
        Command::Version => {
            let version = make_client(args, &config, None)?.version().await?;
            if args.json {
                print_json(&version)?;
            } else {
                println!("Game version  {}", version.game_version);
            }
        }
        Command::Fetch { select } => {
            let dataset = selection(select, &config, None)?.ok_or_else(|| {
                usage("select a collection, use --all, or set dataset.collections in dofusdb.toml")
            })?;
            let manifest = export::fetch_with_options(
                &make_client(args, &config, None)?,
                &directory,
                &dataset,
                select.acquisition_options(&config),
            )
            .await?;
            if args.json {
                print_json(&manifest)?;
            } else {
                summary(&manifest, &directory, start);
            }
        }
        Command::Update { select, force } => {
            let update = export::update_with_options(
                &directory,
                *force,
                select.acquisition_options(&config),
                |local| -> Result<_, Failure> {
                    let dataset = selection(select, &config, local)?;
                    let client = make_client(args, &config, local)?;
                    Ok((client, dataset))
                },
            )
            .await?;
            if args.json {
                print_json(&update)?;
            } else if update.updated {
                summary(&update.manifest, &directory, start);
            } else {
                println!(
                    "Dataset is current (game version {})",
                    game(&update.manifest)
                );
            }
        }
        Command::Check => {
            let local = export::read_manifest(&directory)?;
            let result =
                export::check(&make_client(args, &config, local.as_ref())?, local.as_ref()).await;
            if args.json {
                print_json(&result)?;
            } else {
                println!(
                    "Local version   {}",
                    result.local_version.as_deref().unwrap_or("unknown")
                );
                println!(
                    "Remote version  {}",
                    result.remote_version.as_deref().unwrap_or("unknown")
                );
                println!(
                    "{}",
                    match result.status {
                        CheckStatus::Current => "Game versions match",
                        CheckStatus::Different => "Update available",
                        CheckStatus::Missing => "No local dataset",
                        CheckStatus::Unknown => "Unable to compare versions",
                    }
                );
                if let Some(error) = result.remote_error {
                    eprintln!("Remote version lookup failed: {error}");
                }
            }
            return Ok(match result.status {
                CheckStatus::Current => 0,
                CheckStatus::Different => 10,
                CheckStatus::Missing => 11,
                CheckStatus::Unknown => 12,
            });
        }
        Command::Validate {
            directory: explicit,
        } => {
            let directory = explicit.as_ref().unwrap_or(&directory);
            let manifest = export::validate(directory)?;
            if args.json {
                print_json(&serde_json::json!({"valid": true, "manifest": manifest}))?;
            } else {
                println!(
                    "Validated {} collection(s) in {}",
                    manifest.collections.len(),
                    directory.display()
                );
            }
        }
        Command::Diff { old, new, detailed } => {
            let diff = export::compare(old, new, *detailed)?;
            if args.json {
                print_json(&diff)?;
            } else {
                println!(
                    "Game version  {} → {}",
                    diff.old_version.as_deref().unwrap_or("unknown"),
                    diff.new_version.as_deref().unwrap_or("unknown")
                );
                if diff.source_changed {
                    println!("API origins differ");
                }
                for (name, coverage) in diff.coverage_changes {
                    println!(
                        "{name}: coverage changed ({} → {})",
                        coverage_text(coverage.old_filters),
                        coverage_text(coverage.new_filters)
                    );
                }
                for (name, counts) in diff.collections {
                    println!(
                        "{name}: {} added, {} removed, {} modified",
                        counts.added, counts.removed, counts.modified
                    );
                    if let Some(ids) = counts.ids {
                        println!(
                            "  added {:?} · removed {:?} · modified {:?}",
                            ids.added, ids.removed, ids.modified
                        );
                    }
                }
            }
        }
    }
    Ok(0)
}

fn selection(
    select: &Select,
    config: &config::Config,
    local: Option<&Manifest>,
) -> Result<Option<Dataset>, Failure> {
    let explicit_names = select.all || !select.collections.is_empty();
    let changed = explicit_names
        || !select.filter.is_empty()
        || select.pretty
        || select.compact
        || config.dataset.collections.is_some()
        || config.dataset.filters.is_some()
        || config.output.pretty.is_some();
    if !changed {
        return Ok(None);
    }
    let previous = local.map(Dataset::from_manifest);
    let names = if select.all {
        COLLECTIONS
            .iter()
            .map(|entry| entry.name.to_owned())
            .collect()
    } else if explicit_names {
        select.collections.clone()
    } else if let Some(names) = &config.dataset.collections {
        names.clone()
    } else {
        previous
            .as_ref()
            .map(|value| value.selection.keys().cloned().collect())
            .unwrap_or_default()
    };
    if names.is_empty() {
        return Err(usage("select at least one collection or use --all"));
    }
    if !select.filter.is_empty() && names.len() != 1 {
        return Err(usage(
            "--filter requires exactly one collection; configure per-collection filters in TOML",
        ));
    }
    let mut selection = Selection::new();
    for name in names {
        collection(&name).map_err(|error| usage(error.to_string()))?;
        let filters = if !select.filter.is_empty() {
            parse_filters(&select.filter).map_err(|error| usage(error.to_string()))?
        } else if let Some(filters) = &config.dataset.filters {
            filters.get(&name).cloned().unwrap_or_default()
        } else if !explicit_names && config.dataset.collections.is_none() {
            previous
                .as_ref()
                .and_then(|dataset| dataset.selection.get(&name))
                .cloned()
                .unwrap_or_default()
        } else {
            Default::default()
        };
        if selection.insert(name.clone(), filters).is_some() {
            return Err(usage(format!(
                "collection {name:?} was selected more than once"
            )));
        }
    }
    let pretty = if select.pretty || select.compact {
        select.pretty
    } else {
        config
            .output
            .pretty
            .or_else(|| local.map(|manifest| manifest.pretty))
            .unwrap_or_default()
    };
    Ok(Some(Dataset { selection, pretty }))
}

fn make_client(
    args: &Cli,
    config: &config::Config,
    local: Option<&Manifest>,
) -> Result<Client, Failure> {
    let defaults = ApiOptions {
        base_url: local.map_or_else(
            || dofusdb_fetcher::client::DEFAULT_BASE_URL.into(),
            |manifest| manifest.source.base_url.clone(),
        ),
        ..ApiOptions::default()
    };
    let mut options = config.api.apply(defaults);
    options.base_url = args.base_url.clone().unwrap_or(options.base_url);
    options.timeout = args.timeout.map_or(options.timeout, Duration::from_secs);
    options.max_retries = args.retries.unwrap_or(options.max_retries);
    options.concurrency = args.concurrency.unwrap_or(options.concurrency);
    options.delay = args.delay.map_or(options.delay, Duration::from_millis);
    let (quiet, verbose, terminal) = (args.quiet, args.verbose, io::stderr().is_terminal());
    let last = Mutex::new(None::<Instant>);
    Client::with_events(options, move |event| {
        if quiet {
            return;
        }
        match event {
            Event::Version { game_version } => eprintln!(
                "Game version  {}",
                game_version.as_deref().unwrap_or("unknown")
            ),
            Event::Warning { message } => eprintln!("Warning: {message}"),
            Event::Retry {
                endpoint,
                attempt,
                wait,
                reason,
            } => eprintln!(
                "Retry {attempt} for {endpoint} in {:.2}s ({reason})",
                wait.as_secs_f64()
            ),
            Event::Progress {
                collection,
                received,
                total,
            } if verbose
                || (terminal
                    && last.lock().is_ok_and(|mut last| {
                        let now = Instant::now();
                        let show = last.is_none_or(|last| {
                            now.duration_since(last) >= Duration::from_millis(750)
                        });
                        if show {
                            *last = Some(now);
                        }
                        show
                    })) =>
            {
                eprintln!("{collection:<18} {received}/{total} records")
            }
            Event::Complete {
                collection,
                count,
                size_bytes,
                elapsed,
            } => eprintln!(
                "{collection:<18} {count} records · {size_bytes} bytes · {:.2}s",
                elapsed.as_secs_f64()
            ),
            Event::Progress { .. } => {}
        }
    })
    .map_err(|error| usage(error.to_string()))
}

fn print_json(value: &(impl Serialize + ?Sized)) -> Result<(), Failure> {
    let mut encoded = serde_json::to_vec(value).map_err(output_error)?;
    encoded.push(b'\n');
    io::stdout()
        .lock()
        .write_all(&encoded)
        .map_err(output_error)
}

fn output_error(error: impl std::fmt::Display) -> Failure {
    Failure {
        code: 1,
        kind: "output",
        message: format!("cannot write output: {error}"),
    }
}

fn game(manifest: &Manifest) -> &str {
    manifest.game_version.as_deref().unwrap_or("unknown")
}

fn summary(manifest: &Manifest, directory: &std::path::Path, start: Instant) {
    let records: usize = manifest.collections.values().map(|entry| entry.count).sum();
    let bytes: u64 = manifest
        .collections
        .values()
        .map(|entry| entry.size_bytes)
        .sum();
    println!(
        "{records} records · {bytes} bytes · {:.2}s · game version {} · {}",
        start.elapsed().as_secs_f64(),
        game(manifest),
        directory.display()
    );
}

fn coverage_text(filters: Option<dofusdb_fetcher::Filters>) -> String {
    match filters {
        None => "absent".into(),
        Some(filters) if filters.is_empty() => "unfiltered".into(),
        Some(filters) => format!("{filters:?}"),
    }
}
