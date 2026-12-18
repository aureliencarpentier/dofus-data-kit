#[path = "cli/config.rs"]
mod config;
#[path = "cli/interrupt.rs"]
mod interrupt;

use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand, error::ErrorKind};
use dofus_data_kit::{
    ApiOptions, COLLECTIONS, Client, Event, Selection,
    collections::{collection, parse_filters},
    export::{self, AcquisitionOptions, CheckStatus, Dataset, Manifest},
};
use serde::Serialize;

static FETCH_HELP: LazyLock<String> = LazyLock::new(|| {
    let collections: String = COLLECTIONS
        .iter()
        .map(|entry| format!("  {:<18} {}\n", entry.name, entry.description))
        .collect();
    format!(
        r#"Choose collections by name, use --all, or set dataset.collections in TOML.
Each export contains one JSON file per collection and a manifest.json file.

Available collections:
{collections}
Examples:
  dofusdk fetch items effects --out ./export
  dofusdk fetch items --filter 'level[$gte]=190' --out ./high-level-items
  dofusdk fetch --all --require-version --out ./full-export"#
    )
});

#[derive(Debug, Parser)]
#[command(
    name = "dofusdk",
    version,
    about = "Export DofusDB game data to JSON and keep it up to date.",
    long_about = "Download complete records from DofusDB, with one JSON file per collection \
                  and a manifest that records the game version, filters and file checksums.",
    after_help = "Examples:
  dofusdk list
  dofusdk fetch items effects --out ./export
  dofusdk validate ./export
  dofusdk update --out ./export

Run 'dofusdk <command> --help' for command-specific options."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
    #[arg(
        long,
        global = true,
        value_name = "FILE",
        help_heading = "Dataset options",
        help = "Read settings from FILE (default: ./dofusdb.toml, if present)"
    )]
    config: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        value_name = "DIR",
        help_heading = "Dataset options",
        help = "Set the export directory (default: ./dofusdb-data)"
    )]
    out: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        value_name = "URL",
        help_heading = "HTTP options (online commands)",
        help = "Set the API URL (default: https://api.dofusdb.fr)"
    )]
    base_url: Option<String>,
    #[arg(long, global = true, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..=86400), help_heading = "HTTP options (online commands)", help = "Set the timeout per request (default: 30 seconds)")]
    timeout: Option<u64>,
    #[arg(long, global = true, value_name = "COUNT", value_parser = clap::value_parser!(u32).range(0..=20), help_heading = "HTTP options (online commands)", help = "Set the retry limit per request (default: 5, maximum: 20)")]
    retries: Option<u32>,
    #[arg(
        long,
        global = true,
        value_name = "COUNT",
        help_heading = "HTTP options (online commands)",
        help = "Limit concurrent requests (default: 2, range: 1–64)"
    )]
    concurrency: Option<usize>,
    #[arg(long, global = true, value_name = "MS", value_parser = clap::value_parser!(u64).range(0..=86400000), help_heading = "HTTP options (online commands)", help = "Space out request starts (default: 150 ms)")]
    delay: Option<u64>,
    #[arg(
        long,
        global = true,
        help_heading = "Output options",
        help = "Write the result or error as JSON to stdout"
    )]
    json: bool,
    #[arg(
        long,
        global = true,
        conflicts_with = "verbose",
        help_heading = "Output options",
        help = "Hide progress messages and warnings"
    )]
    quiet: bool,
    #[arg(
        long,
        global = true,
        help_heading = "Output options",
        help = "Log every page and retry to stderr"
    )]
    verbose: bool,
    #[arg(
        long,
        global = true,
        help_heading = "Output options",
        help = "Disable colored diagnostics (also honors NO_COLOR)"
    )]
    no_color: bool,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show the game version reported by DofusDB
    #[command(after_help = "Use 'dofusdk --version' for the installed CLI version.")]
    Version,
    /// List the collection names accepted by fetch and update
    #[command(after_help = "Example: dofusdk list --json")]
    List,
    /// Download collections and write a dataset
    #[command(after_help = FETCH_HELP.as_str())]
    Fetch {
        #[command(flatten)]
        select: Select,
    },
    /// Check whether the local export and DofusDB report the same game version
    #[command(
        after_help = "Reads the local manifest and queries the API for the game version.
Use 'validate' to check the files in an export.

Exit codes:
   0  Game versions match
  10  Game versions differ
  11  Local manifest is missing
  12  Game versions could not be compared

Example: dofusdk check --out ./export --json"
    )]
    Check,
    /// Refresh an export when its version, settings or local files change
    #[command(
        after_help = "Reuses the selection and filters in the local manifest unless you override
them with command-line options or TOML settings. Use --force to download again
even when the game version matches.

Examples:
  dofusdk update --out ./export
  dofusdk update --out ./export --force"
    )]
    Update {
        #[command(flatten)]
        select: Select,
        #[arg(long, help = "Download even when the game version is unchanged")]
        force: bool,
    },
    /// Verify an export's files, checksums and record identifiers offline
    #[command(after_help = "Example: dofusdk validate ./export")]
    Validate {
        #[arg(
            value_name = "DIR",
            help = "Export to verify (defaults to the --out or TOML directory)"
        )]
        directory: Option<PathBuf>,
    },
    /// Compare two local exports and report added, removed and modified records
    #[command(
        after_help = "Exit status 0 means the comparison completed, even when it found changes.

Example: dofusdk diff ./previous ./export --detailed --json"
    )]
    Diff {
        #[arg(value_name = "OLD", help = "Directory containing the baseline export")]
        old: PathBuf,
        #[arg(
            value_name = "NEW",
            help = "Directory containing the export to compare"
        )]
        new: PathBuf,
        #[arg(
            long,
            help = "Include identifiers of added, removed and modified records"
        )]
        detailed: bool,
    },
}

#[derive(Debug, Args)]
struct Select {
    #[arg(
        value_name = "COLLECTION",
        conflicts_with = "all",
        help = "Collection name from 'dofusdk list'"
    )]
    collections: Vec<String>,
    #[arg(
        long,
        help = "Allow removing collections or switching to a different nonempty filter set"
    )]
    replace: bool,
    #[arg(
        long,
        conflicts_with = "no_require_version",
        help = "Require matching game version reads before and after the download"
    )]
    require_version: bool,
    #[arg(
        long,
        help = "Allow an unknown game version at the start (overrides TOML)"
    )]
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
        help = "Apply a repeatable filter to one selected collection"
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

impl From<dofus_data_kit::Error> for Failure {
    fn from(error: dofus_data_kit::Error) -> Self {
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
                let names: Vec<_> = COLLECTIONS.iter().map(|entry| entry.name).collect();
                usage(format!(
                    "select a collection, use --all, or set dataset.collections in TOML\n\
                     Available collections: {}",
                    names.join(", ")
                ))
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
            || dofus_data_kit::client::DEFAULT_BASE_URL.into(),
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

fn coverage_text(filters: Option<dofus_data_kit::Filters>) -> String {
    match filters {
        None => "absent".into(),
        Some(filters) if filters.is_empty() => "unfiltered".into(),
        Some(filters) => format!("{filters:?}"),
    }
}
