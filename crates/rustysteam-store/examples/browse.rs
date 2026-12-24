//! Prints the storefront, or search results, then a category and the news of an app. Needs network access but no account.
//!
//! `cargo run -p rustysteam-store --example browse -- [search term]`

use rustysteam_store::StoreClient;

#[tokio::main]
async fn main() -> Result<(), rustysteam_store::StoreError> {
    let client = StoreClient::new()?;
    let shelves = match std::env::args().nth(1) {
        Some(term) => vec![("Results", client.search(&term).await?)],
        None => {
            let front = client.storefront().await?;
            let shelves = front.shelves.into_iter();
            shelves.map(|shelf| (shelf.title, shelf.items)).collect()
        }
    };
    for (title, items) in &shelves {
        println!("{title}");
        for item in items {
            let price = item.price.as_ref().map_or("-", |price| &price.current);
            println!("  {:>8}  {:<50} {price}", item.id, item.name);
        }
    }
    if let Some(item) = shelves.first().and_then(|(_, items)| items.first()) {
        println!("{:#?}", client.page(item.id).await?);
        for news in client.news(item.id, 2).await? {
            println!("{} ({:?})\n  {}", news.title, news.image, news.excerpt);
        }
    }
    client.set_country(Some("DE".into()));
    let tags = client.tags().await?;
    if let Some(tag) = tags.first() {
        println!(
            "{} tags; discounted {} games in Germany:",
            tags.len(),
            tag.name
        );
        for item in client.browse(Some(tag.id), true).await?.iter().take(5) {
            println!("  {} {:?}", item.name, item.price);
        }
    }
    Ok(())
}
