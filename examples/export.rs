//! Run with cargo run --example export -- ./data
use std::path::PathBuf;

use dofusdb_fetcher::{ApiOptions, Client, Selection, export};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path: PathBuf = std::env::args_os()
        .nth(1)
        .map_or_else(|| "./data".into(), Into::into);
    let client = Client::new(ApiOptions::default())?;
    let selection = Selection::from([
        ("items".to_owned(), Default::default()),
        ("effects".to_owned(), Default::default()),
    ]);
    let manifest = export::fetch(
        &client,
        &path,
        &export::Dataset {
            selection,
            pretty: false,
        },
    )
    .await?;
    let validated = export::validate(&path)?;
    println!(
        "Saved {} collection(s) to {}",
        validated.collections.len(),
        path.display()
    );
    println!("{}", serde_json::to_string_pretty(&manifest)?);
    Ok(())
}
