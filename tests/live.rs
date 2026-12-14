use std::time::Duration;

use dofusdb_fetcher::{ApiOptions, COLLECTIONS, Client, Error, collections::parse_filters};
use serde::Deserialize;

/// Read a few pages without writing to disk. Run only with production authorization.
#[tokio::test]
#[ignore = "opt-in probe of the production DofusDB API"]
async fn live_api_contract() {
    let client = Client::new(ApiOptions {
        base_url: std::env::var("DOFUSDB_LIVE_BASE_URL")
            .unwrap_or_else(|_| ApiOptions::default().base_url),
        timeout: Duration::from_secs(15),
        max_retries: 0,
        concurrency: 1,
        delay: Duration::from_millis(350),
    })
    .unwrap();
    eprintln!(
        "game version: {}",
        client.version().await.unwrap().game_version
    );
    const COMPLETE: &str = "probe complete";
    for collection in COLLECTIONS {
        let outcome = client
            .pages(collection, &Default::default(), |rows| {
                assert!(!rows.is_empty(), "{}", collection.name);
                Err(Error::Invalid(COMPLETE.into()))
            })
            .await;
        assert!(
            matches!(outcome, Err(Error::Invalid(message)) if message == COMPLETE),
            "{}",
            collection.name
        );
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Item {
        id: i64,
        type_id: u64,
        level: u64,
    }

    for (expressions, allowed_types, min_level) in [
        (vec!["typeId=78"], vec![78], 0),
        (
            vec!["typeId[$in][]=78", "typeId[$in][]=79"],
            vec![78, 79],
            0,
        ),
        (vec!["level[$gte]=190"], vec![], 190),
    ] {
        let filters = parse_filters(
            &expressions
                .iter()
                .map(|value| (*value).into())
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let mut previous = None;
        let mut pages = Vec::new();
        let outcome = client
            .pages(&COLLECTIONS[0], &filters, |rows| {
                assert!(!rows.is_empty());
                for row in rows {
                    let item: Item = serde_json::from_str(row.get()).unwrap();
                    assert!(previous.is_none_or(|id| id < item.id));
                    assert!(allowed_types.is_empty() || allowed_types.contains(&item.type_id));
                    assert!(item.level >= min_level);
                    previous = Some(item.id);
                }
                pages.push(rows.len());
                if min_level != 0 || allowed_types.len() > 1 || pages.len() == 3 {
                    return Err(Error::Invalid(COMPLETE.into()));
                }
                Ok(())
            })
            .await;
        eprintln!("{expressions:?}: page lengths {pages:?}");
        if min_level == 0 && allowed_types.len() == 1 {
            match outcome {
                Ok(count) => assert_eq!(count, pages.iter().sum::<usize>()),
                Err(Error::Invalid(message)) if message == COMPLETE => assert_eq!(pages.len(), 3),
                Err(error) => panic!("{error}"),
            }
        } else {
            assert!(matches!(outcome, Err(Error::Invalid(message)) if message == COMPLETE));
        }
    }
}
