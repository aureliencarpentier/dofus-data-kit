mod support;

use std::{
    fs,
    path::Path,
    process::{Command, Output},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use dofus_data_kit::{
    ApiOptions, COLLECTIONS, Client, Event, Selection,
    collections::{collection, parse_filters},
    export::{self, Dataset},
};
use serde_json::{Value, json};
use support::{Response, Server, page, query};

const RECORD: &str = r#"{"id":1,"name":{"fr":"Épée","en":"Sword","es":"Espada","de":"Schwert","pt":"Espada"},"effects":[{"effectId":111,"from":-10,"to":20,"additionalField":null,"nested":[true,false,null,[],{}]}],"itemSetId":-1,"criterions":"PL>100","legacy":null,"level":-7,"extra":[[],{},-1,123456789012345678901234567890.0000000000000000001,1e10000000000000000000000000000000000000000],"escaped":" } \" x ","$serde_json::private::Number":"preserved"}"#;

fn client(server: &Server) -> Client {
    Client::new(ApiOptions {
        base_url: server.url.clone(),
        max_retries: 0,
        delay: Duration::ZERO,
        ..ApiOptions::default()
    })
    .unwrap()
}

fn run(work: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dofusdk"))
        .current_dir(work)
        .env("NO_COLOR", "1")
        .args(args)
        .output()
        .unwrap()
}

fn parsed(output: &Output, code: i32) -> Value {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| panic!("{error}: {output:?}"))
}

fn dataset(name: &str, pretty: bool) -> Dataset {
    Dataset {
        selection: Selection::from([(name.into(), Default::default())]),
        pretty,
    }
}

#[tokio::test]
async fn respects_effective_pagination_and_preserves_filters() {
    let server = Server::start(|url, _| {
        assert_eq!(query(url, "$limit"), ["50"]);
        assert_eq!(query(url, "$sort[id]"), ["1"]);
        assert_eq!(query(url, "typeId[$in][]"), ["78", "A+B=&"]);
        match query(url, "$skip")[0].as_str() {
            "0" => page(3, 2, 0, &format!("[{RECORD},{{\"id\":2}}]")),
            "2" => page(3, 2, 2, r#"[{"id":3}]"#),
            _ => panic!("unexpected skip"),
        }
    });
    let filters =
        parse_filters(&["typeId[$in][]=78".into(), "typeId[$in][]=A+B=&".into()]).unwrap();
    let mut records = Vec::new();
    let count = client(&server)
        .pages(collection("items").unwrap(), &filters, |rows| {
            records.extend(rows.iter().map(|row| row.get().to_owned()));
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(count, 3);
    assert_eq!(records[0], RECORD);
    assert_eq!(server.requests().len(), 2);
    assert!(parse_filters(&["$skip=10".into()]).is_err());
    assert!(parse_filters(&["$select[]=id".into()]).is_err());
    assert!(parse_filters(&["name=foo".into(), "name=bar".into()]).is_err());
}

#[tokio::test]
async fn rejects_inconsistent_pagination() {
    for (last, diagnostic) in [
        (
            r#"{"total":2,"skip":0,"limit":1,"data":[{"id":1}]}"#,
            "different offset",
        ),
        (
            r#"{"total":2,"skip":1,"limit":1,"data":[{"id":1}]}"#,
            "duplicate identifier",
        ),
        (r#"{"total":2,"skip":1,"limit":1,"data":[]}"#, "empty page"),
        (
            r#"{"total":3,"skip":1,"limit":1,"data":[{"id":2}]}"#,
            "changed the collection total",
        ),
        (
            r#"{"total":2,"skip":1,"limit":1,"data":[{"id":2},{"id":3}]}"#,
            "inconsistent",
        ),
        (
            r#"{"total":2,"skip":1,"limit":1,"data":[{"missing":true}]}"#,
            "missing identifier",
        ),
        (r#"{"total":2,"skip":1,"data":[{"id":2}]}"#, "missing field"),
    ] {
        let server = Server::start(move |_, index| {
            if index == 0 {
                page(2, 1, 0, r#"[{"id":1}]"#)
            } else {
                Response::new(200, last)
            }
        });
        let error = client(&server)
            .pages(
                collection("items").unwrap(),
                &Default::default(),
                |_| Ok(()),
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains(diagnostic), "{error}");
        assert_eq!(server.requests().len(), 2);
    }
    let empty = Server::start(|_, _| page(0, 0, 0, "[]"));
    let count = client(&empty)
        .pages(collection("effects").unwrap(), &Default::default(), |_| {
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn retries_transient_responses_and_honors_retry_after() {
    let server = Server::start(|_, index| match index {
        0 => Response {
            headers: vec![("Retry-After", "1")],
            ..Response::new(429, "{}")
        },
        1 => Response::new(503, "{}"),
        _ => Response::new(200, r#"{"version":"4.2.0.1"}"#),
    });
    let events = Arc::new(Mutex::new(Vec::new()));
    let output = events.clone();
    let client = Client::with_events(
        ApiOptions {
            base_url: server.url.clone(),
            max_retries: 2,
            delay: Duration::ZERO,
            ..ApiOptions::default()
        },
        move |event| output.lock().unwrap().push(event),
    )
    .unwrap();
    let start = Instant::now();
    assert_eq!(client.version().await.unwrap().game_version, "4.2.0.1");
    assert!(start.elapsed() >= Duration::from_secs(1));
    assert_eq!(server.requests().len(), 3);
    assert_eq!(
        events
            .lock()
            .unwrap()
            .iter()
            .filter(|event| matches!(event, Event::Retry { .. }))
            .count(),
        2
    );
}

#[tokio::test]
async fn permanent_failures_are_final_and_timeouts_are_bounded() {
    for (status, body, delay, diagnostic, expected) in [
        (404, "{}", Duration::ZERO, "404", 1),
        (400, "{}", Duration::ZERO, "400", 1),
        (200, "{", Duration::ZERO, "invalid JSON", 1),
        (503, "{}", Duration::ZERO, "503", 2),
        (200, "{}", Duration::from_millis(400), "timed out", 2),
    ] {
        let server = Server::start(move |_, _| Response {
            delay,
            ..Response::new(status, body)
        });
        let client = Client::new(ApiOptions {
            base_url: format!("{}/prefix/", server.url),
            timeout: Duration::from_millis(150),
            max_retries: 1,
            delay: Duration::ZERO,
            ..ApiOptions::default()
        })
        .unwrap();
        let error = client.version().await.unwrap_err().to_string();
        assert!(error.contains(diagnostic), "{error}");
        let requests = server.requests();
        assert_eq!(requests.len(), expected, "{diagnostic}");
        assert_eq!(requests[0].path(), "/prefix/version/");
    }
}

#[tokio::test]
async fn body_timeout_reports_collection_offset_and_attempts() {
    let server = Server::start(|url, _| {
        if query(url, "$skip") == ["0"] {
            page(2, 1, 0, r#"[{"id":1}]"#)
        } else {
            Response {
                body_delay: Duration::from_secs(2),
                ..page(2, 1, 1, r#"[{"id":2}]"#)
            }
        }
    });
    let client = Client::new(ApiOptions {
        base_url: server.url.clone(),
        timeout: Duration::from_millis(350),
        max_retries: 1,
        delay: Duration::ZERO,
        ..ApiOptions::default()
    })
    .unwrap();
    let error = client
        .pages(&COLLECTIONS[0], &Default::default(), |_| Ok(()))
        .await
        .unwrap_err();
    assert_eq!(error.kind(), "timeout", "{error}");
    let message = error.to_string();
    for detail in ["/items", "offset 1", "2 attempt", "response body"] {
        assert!(message.contains(detail), "{message}");
    }
    assert_eq!(server.requests().len(), 3);
}

#[test]
fn cli_reports_network_errors_as_json() {
    let work = tempfile::tempdir().unwrap();
    for (response, kind) in [
        (Response::new(429, ""), "http"),
        (Response::new(200, "{"), "invalid_json"),
        (Response::new(200, "{}"), "api_contract"),
        (
            Response {
                delay: Duration::from_secs(2),
                ..Response::new(200, "{}")
            },
            "timeout",
        ),
    ] {
        let server = Server::start(move |_, _| Response {
            delay: response.delay,
            ..Response::new(response.status, &response.body)
        });
        let result = run(
            work.path(),
            &[
                "version",
                "--base-url",
                &server.url,
                "--timeout",
                "1",
                "--retries",
                "0",
                "--json",
            ],
        );
        assert_eq!(parsed(&result, 1)["error_kind"], kind);
        assert_eq!(server.requests().len(), 1);
    }
    let server = Server::start(|_, _| unreachable!());
    let url = server.url.clone();
    drop(server);
    let result = run(
        work.path(),
        &["version", "--base-url", &url, "--retries", "0", "--json"],
    );
    assert_eq!(parsed(&result, 1)["error_kind"], "connection");
}

#[test]
fn replacement_is_explicit_and_version_policy_overrides_toml() {
    let server = Server::start(|url, _| match url.path() {
        "/version/" => Response::new(404, ""),
        "/items" | "/effects" => page(1, 1, 0, r#"[{"id":1}]"#),
        _ => unreachable!(),
    });
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    fs::write(dir.join("dofusdb.toml"), format!(
        "[api]\nbase_url = {:?}\nmax_retries = 0\ndelay_ms = 0\n[dataset]\nrequire_version = true",
        server.url
    )).unwrap();
    let run = |args: &[&str]| run(dir, args);
    let failure = parsed(&run(&["fetch", "items", "effects", "--json"]), 1);
    assert_eq!(failure["error_kind"], "http", "{failure}");
    assert_eq!(server.requests().len(), 1);
    let first = parsed(
        &run(&[
            "fetch",
            "items",
            "effects",
            "--no-require-version",
            "--json",
        ]),
        0,
    );
    assert!(first["game_version"].is_null());
    let requests = server.requests().len();
    let failure = parsed(&run(&["update", "items", "--force", "--json"]), 1);
    assert_eq!(failure["error_kind"], "replacement_required");
    assert!(failure["error"].as_str().unwrap().contains("effects"));
    assert_eq!(server.requests().len(), requests);
    let out = dir.join("dofusdb-data");
    let original = fs::read(out.join("manifest.json")).unwrap();
    fs::write(out.join("notes.txt"), "keep").unwrap();
    parsed(
        &run(&[
            "update",
            "items",
            "--force",
            "--replace",
            "--require-version",
            "--json",
        ]),
        1,
    );
    assert_eq!(fs::read(out.join("manifest.json")).unwrap(), original);
    let next = parsed(
        &run(&[
            "update",
            "items",
            "--force",
            "--replace",
            "--no-require-version",
            "--json",
        ]),
        0,
    );
    assert_eq!(
        next["manifest"]["collections"].as_object().unwrap().len(),
        1
    );
    assert!(!out.join("effects.json").exists());
    assert_eq!(fs::read_to_string(out.join("notes.txt")).unwrap(), "keep");
}

#[test]
fn cli_workflow_and_exit_codes() {
    let version = Arc::new(AtomicUsize::new(1));
    let state = version.clone();
    let server = Server::start(move |url, _| {
        let version = state.load(Ordering::Relaxed);
        if url.path() == "/version/" {
            return Response::new(200, format!(r#"{{"version":"9.0.0.{version}"}}"#));
        }
        let name = url.path().strip_prefix('/').unwrap();
        let definition = collection(name).unwrap();
        assert_eq!(
            query(url, &format!("$sort[{}]", definition.id_field)),
            ["1"]
        );
        if name == "items" {
            return page(1, 50, 0, &format!("[{RECORD}]"));
        }
        page(1, 50, 0, &format!("[{{\"{}\":123}}]", definition.id_field))
    });
    let working = tempfile::tempdir().unwrap();
    let work = working.path();
    let check = run(
        work,
        &[
            "check",
            "--json",
            "--base-url",
            &server.url,
            "--out",
            "my dataset",
        ],
    );
    assert_eq!(parsed(&check, 11)["status"], "missing");
    assert!(run(work, &["--help"]).status.success());
    assert!(
        String::from_utf8_lossy(&run(work, &["--version"]).stdout)
            .contains(env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(
        parsed(
            &run(work, &["version", "--base-url", &server.url, "--json"]),
            0
        )["game_version"],
        "9.0.0.1"
    );
    assert_eq!(
        parsed(&run(work, &["list", "--json"]), 0)
            .as_array()
            .unwrap()
            .len(),
        COLLECTIONS.len()
    );
    assert!(parsed(&run(work, &["fetch", "--json"]), 2)["error"].is_string());
    assert!(parsed(&run(work, &["fetch", "--wat", "--json"]), 2)["error"].is_string());

    let fetched = run(
        work,
        &[
            "fetch",
            "--all",
            "--out",
            "my dataset",
            "--base-url",
            &server.url,
            "--delay",
            "0",
            "--pretty",
            "--json",
        ],
    );
    let manifest = parsed(&fetched, 0);
    assert_eq!(
        manifest["collections"].as_object().unwrap().len(),
        COLLECTIONS.len()
    );
    let schema = serde_json::from_str(include_str!("../schemas/manifest.schema.json")).unwrap();
    jsonschema::validate(&schema, &manifest).unwrap();
    assert!(!fetched.stderr.is_empty());
    assert!(fetched.stderr.starts_with(b"Game version"));
    let dest = work.join("my dataset");
    assert!(
        fs::read_to_string(dest.join("items.json"))
            .unwrap()
            .contains("123456789012345678901234567890.0000000000000000001")
    );
    assert!(
        fs::read_to_string(dest.join("items.json"))
            .unwrap()
            .contains("\"$serde_json::private::Number\": \"preserved\"")
    );
    assert_eq!(
        parsed(&run(work, &["validate", "my dataset", "--json"]), 0)["valid"],
        true
    );
    let requests = server.requests().len();
    assert_eq!(
        parsed(&run(work, &["check", "--out", "my dataset", "--json"]), 0)["status"],
        "current"
    );
    assert_eq!(server.requests().len(), requests + 1);
    assert_eq!(
        parsed(&run(work, &["update", "--out", "my dataset", "--json"]), 0)["updated"],
        false
    );

    fs::remove_file(dest.join("effects.json")).unwrap();
    fs::write(dest.join("notes.txt"), "keep me").unwrap();
    assert_eq!(
        parsed(&run(work, &["validate", "my dataset", "--json"]), 1)["exit_code"],
        1
    );
    assert_eq!(
        parsed(
            &run(
                work,
                &["update", "--out", "my dataset", "--delay", "0", "--json"]
            ),
            0
        )["reason"],
        "invalid_local_data"
    );
    version.store(2, Ordering::Relaxed);
    assert_eq!(
        parsed(&run(work, &["check", "--out", "my dataset", "--json"]), 10)["remote_version"],
        "9.0.0.2"
    );
    assert_eq!(
        parsed(
            &run(
                work,
                &["update", "--out", "my dataset", "--delay", "0", "--json"]
            ),
            0
        )["reason"],
        "version_changed"
    );
    assert_eq!(
        parsed(
            &run(
                work,
                &[
                    "update",
                    "items",
                    "--filter",
                    "level[$gte]=190",
                    "--replace",
                    "--out",
                    "my dataset",
                    "--delay",
                    "0",
                    "--quiet",
                    "--json"
                ]
            ),
            0
        )["reason"],
        "configuration_changed"
    );
    assert_eq!(
        fs::read_to_string(dest.join("notes.txt")).unwrap(),
        "keep me"
    );
    assert!(!dest.join("effects.json").exists());
    assert_eq!(
        query(
            &server
                .requests()
                .into_iter()
                .rev()
                .find(|url| url.path() == "/items")
                .unwrap(),
            "level[$gte]"
        ),
        ["190"]
    );
    assert_eq!(
        parsed(
            &run(
                work,
                &[
                    "update",
                    "--out",
                    "my dataset",
                    "--force",
                    "--quiet",
                    "--json"
                ]
            ),
            0
        )["reason"],
        "forced"
    );

    fs::create_dir(work.join("collision")).unwrap();
    fs::write(work.join("collision/items.json"), "foreign").unwrap();
    let refused = run(
        work,
        &[
            "fetch",
            "items",
            "--out",
            "collision",
            "--base-url",
            &server.url,
            "--delay",
            "0",
            "--json",
        ],
    );
    assert!(
        parsed(&refused, 1)["error"]
            .as_str()
            .unwrap()
            .contains("unmanaged file")
    );
    assert_eq!(
        fs::read_to_string(work.join("collision/items.json")).unwrap(),
        "foreign"
    );
}

#[test]
fn config_and_cli_precedence() {
    let server = Server::start(|url, _| {
        if url.path() == "/version/" {
            return Response::new(200, r#""example""#);
        }
        assert_eq!(url.path(), "/items");
        assert_eq!(query(url, "typeId"), ["cli"]);
        page(0, 50, 0, "[]")
    });
    let working = tempfile::tempdir().unwrap();
    let work = working.path();
    fs::write(
        work.join("dofusdb.toml"),
        r#"
[api]
base_url = "http://127.0.0.1:1"
delay_ms = 10
[dataset]
collections = ["items"]
[dataset.filters.items]
typeId = ["configured"]
[output]
directory = "configured out"
pretty = true
"#,
    )
    .unwrap();
    let result = run(
        work,
        &[
            "fetch",
            "--base-url",
            &server.url,
            "--delay",
            "0",
            "--out",
            "CLI out",
            "--compact",
            "--filter",
            "typeId=cli",
            "--quiet",
            "--json",
        ],
    );
    let manifest = parsed(&result, 0);
    assert!(result.stderr.is_empty());
    assert_eq!(manifest["pretty"], false);
    assert_eq!(manifest["source"]["base_url"], server.url);
    assert_eq!(
        manifest["collections"]["items"]["filters"]["typeId"],
        json!(["cli"])
    );
    assert!(work.join("CLI out/items.json").exists());
    assert!(!work.join("configured out").exists());
    fs::write(work.join("dofusdb.toml"), "[api]\nconcurrency=-1\n").unwrap();
    assert!(
        parsed(&run(work, &["fetch", "--json"]), 2)["error"]
            .as_str()
            .unwrap()
            .contains("concurrency")
    );
    assert!(
        parsed(
            &run(work, &["list", "--config", "missing.toml", "--json"]),
            2
        )["error"]
            .as_str()
            .unwrap()
            .contains("missing.toml")
    );
}

#[test]
fn update_merges_formatting_and_explicit_filters_with_manifest_coverage() {
    let server = Server::start(|url, _| {
        if url.path() == "/version/" {
            return Response::new(200, r#""example""#);
        }
        page(0, 50, 0, "[]")
    });
    let working = tempfile::tempdir().unwrap();
    let work = working.path();
    parsed(
        &run(
            work,
            &[
                "fetch",
                "items",
                "--filter",
                "typeId=78",
                "--base-url",
                &server.url,
                "--delay",
                "0",
                "--json",
            ],
        ),
        0,
    );
    let config = work.join("dofusdb.toml");
    fs::write(&config, "[api]\ndelay_ms=0").unwrap();
    let update = parsed(&run(work, &["update", "--pretty", "--json"]), 0);
    assert_eq!(update["manifest"]["pretty"], true);
    assert_eq!(
        update["manifest"]["collections"]["items"]["filters"]["typeId"],
        json!(["78"])
    );
    fs::write(
        &config,
        "[api]\ndelay_ms=0\n[dataset.filters.items]\ntypeId=['79']",
    )
    .unwrap();
    assert_eq!(
        parsed(&run(work, &["update", "--force", "--json"]), 1)["error_kind"],
        "replacement_required"
    );
    let update = parsed(&run(work, &["update", "--replace", "--json"]), 0);
    assert_eq!(update["manifest"]["source"]["base_url"], server.url);
    assert_eq!(
        update["manifest"]["collections"]["items"]["filters"]["typeId"],
        json!(["79"])
    );
    let requests = server.requests();
    let types: Vec<_> = requests
        .iter()
        .filter(|url| url.path() == "/items")
        .map(|url| query(url, "typeId"))
        .collect();
    assert_eq!(types, [["78"], ["78"], ["79"]]);
}

#[tokio::test]
async fn semantic_diff_reports_different_coverage_and_exact_numbers() {
    let server = Server::start(|url, index| {
        if url.path() == "/version/" {
            return Response::new(200, r#""synthetic""#);
        }
        if url.path() == "/effects" {
            return page(0, 50, 0, "[]");
        }
        if index < 3 {
            page(
                3,
                50,
                0,
                r#"[{"id":1,"obj":{"b":1e3000,"a":null},"marker":{"$serde_json::private::Number":"odd"}},{"id":2,"v":[1,2],"number":0.00000000000000000001},{"id":12345678901234567890123456}]"#,
            )
        } else {
            page(
                3,
                50,
                0,
                r#"[{"obj":{"a":null,"b":10.00e2999},"marker":{"$serde_json::private::Number":"odd"},"id":1},{"v":[2,1],"id":2,"number":0.00000000000000000002},{"id":"new"}]"#,
            )
        }
    });
    let work = tempfile::tempdir().unwrap();
    let old = work.path().join("old");
    let new = work.path().join("new");
    let client = client(&server);
    export::fetch(&client, &old, &dataset("items", false))
        .await
        .unwrap();
    let mut changed = dataset("items", true);
    changed
        .selection
        .get_mut("items")
        .unwrap()
        .insert("level".into(), vec!["200".into()]);
    changed
        .selection
        .insert("effects".into(), Default::default());
    export::fetch(&client, &new, &changed).await.unwrap();
    let result = run(work.path(), &["diff", "old", "new", "--detailed", "--json"]);
    let diff = parsed(&result, 0);
    let items = &diff["collections"]["items"];
    assert_eq!(items["added"], 1);
    assert_eq!(items["modified"], 1);
    assert_eq!(items["removed"], 1);
    assert_eq!(items["ids"]["modified"], json!([2]));
    assert_eq!(
        items["ids"]["removed"][0].to_string(),
        "12345678901234567890123456"
    );
    assert_eq!(
        diff["coverage_changes"]["effects"]["old_filters"],
        Value::Null
    );
    assert_eq!(
        diff["coverage_changes"]["items"]["new_filters"]["level"],
        json!(["200"])
    );
}

#[tokio::test]
async fn changing_version_preserves_the_previous_export() {
    let state = Arc::new(AtomicUsize::new(0));
    let version = state.clone();
    let server = Server::start(move |url, _| {
        if url.path() == "/version/" {
            let phase = version.load(Ordering::Relaxed);
            if phase == 1 {
                version.store(2, Ordering::Relaxed);
            }
            return Response::new(200, format!("\"synthetic-{phase}\""));
        }
        page(1, 50, 0, r#"[{"id":9}]"#)
    });
    let client = client(&server);
    let work = tempfile::tempdir().unwrap();
    let dest = work.path();
    export::fetch(&client, dest, &dataset("items", false))
        .await
        .unwrap();
    let old = fs::read(dest.join("manifest.json")).unwrap();
    state.store(1, Ordering::Relaxed);
    let error = export::fetch(&client, dest, &dataset("items", true))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("version changed"), "{error}");
    assert_eq!(fs::read(dest.join("manifest.json")).unwrap(), old);
    assert!(export::validate(dest).is_ok());
    assert!(!fs::read_dir(dest).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".dofusdb-stage")
    }));
}

#[tokio::test]
async fn missing_version_is_explicit() {
    let server = Server::start(|url, _| {
        if url.path() == "/version/" {
            Response::new(404, "{}")
        } else {
            page(0, 50, 0, "[]")
        }
    });
    let dest = tempfile::tempdir().unwrap();
    let manifest = export::fetch(&client(&server), dest.path(), &dataset("items", false))
        .await
        .unwrap();
    assert_eq!(manifest.game_version, None);
    assert_eq!(
        parsed(&run(dest.path(), &["check", "--out", ".", "--json"]), 12)["status"],
        "unknown"
    );
}

#[cfg(unix)]
#[test]
fn interrupt_cancels_staging_and_other_writers_cannot_enter() {
    let delay = Arc::new(AtomicUsize::new(0));
    let state = delay.clone();
    let server = Server::start(move |url, _| {
        if url.path() == "/version/" {
            return Response::new(200, r#""synthetic""#);
        }
        Response {
            delay: Duration::from_millis(state.load(Ordering::Relaxed) as u64),
            ..page(1, 50, 0, r#"[{"id":1}]"#)
        }
    });
    let dest = tempfile::tempdir().unwrap();
    let work = dest.path();
    let args = [
        "fetch",
        "items",
        "--base-url",
        &server.url,
        "--out",
        ".",
        "--delay",
        "0",
        "--json",
    ];
    parsed(&run(work, &args), 0);
    let original = fs::read(work.join("manifest.json")).unwrap();
    delay.store(600, Ordering::Relaxed);
    let child = Command::new(env!("CARGO_BIN_EXE_dofusdk"))
        .current_dir(work)
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while server.requests().len() < 5 {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    let concurrent = parsed(&run(work, &args), 1);
    assert!(concurrent["error"].as_str().unwrap().contains("lock"));
    // The test owns this direct child and sends a normal user interrupt.
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
    assert_eq!(
        parsed(&child.wait_with_output().unwrap(), 130)["error"],
        "interrupted"
    );
    assert_eq!(fs::read(work.join("manifest.json")).unwrap(), original);
    assert!(export::validate(work).is_ok());
}

#[tokio::test]
async fn client_clones_share_rate_limit_and_concurrency() {
    let ticks = Arc::new(Mutex::new(Vec::new()));
    let record = ticks.clone();
    let server = Server::start(move |_, _| {
        record.lock().unwrap().push(Instant::now());
        Response {
            delay: Duration::from_millis(100),
            ..Response::new(200, r#""synthetic""#)
        }
    });
    let client = Client::new(ApiOptions {
        base_url: server.url.clone(),
        max_retries: 0,
        concurrency: 1,
        delay: Duration::from_millis(150),
        ..ApiOptions::default()
    })
    .unwrap();
    let clone = client.clone();
    let (a, b) = tokio::join!(client.version(), clone.version());
    assert!(a.is_ok() && b.is_ok());
    let ticks = ticks.lock().unwrap();
    assert_eq!(ticks.len(), 2);
    assert!(ticks[1].duration_since(ticks[0]) >= Duration::from_millis(125));
}
