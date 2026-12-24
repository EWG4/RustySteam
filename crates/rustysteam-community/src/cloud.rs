//! Files in the Steam Cloud, and collections made in the official client.
//!
//! Only reads: saves are copied to a folder of the user's choice, never written back.

use crate::error::{CommunityError, Result};
use crate::web::{WebClient, WebLogin};
use rustysteam_proto::raw::Fields;
use rustysteam_proto::{CmSession, methods};
use scraper::{Html, Selector};
use serde::Deserialize;
use std::path::{Component, Path, PathBuf};
use tokio::fs;

methods! {
    DownloadConfig = "CloudConfigStore.Download#1";
}

const MAX_FILE: usize = 1 << 30;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloudApp {
    pub id: u32,
    pub name: String,
    pub files: u32,
    pub size: u64,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct CloudFile {
    pub name: String,
    pub size: u64,
    /// When the file was stored, as text.
    pub written: String,
    /// Whoever knows this address can download the file.
    url: String,
}

impl std::fmt::Debug for CloudFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudFile")
            .field("name", &self.name)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

const PAGE: &str = "https://store.steampowered.com/account/remotestorage";
const MAX_PAGE: usize = 16 << 20;

/// `1.5 MB` as a number of bytes.
fn size(text: &str) -> u64 {
    let text = text.trim().replace(',', "");
    let split = text.find(|c: char| !c.is_ascii_digit() && c != '.');
    let (number, unit) = text.split_at(split.unwrap_or(text.len()));
    let factor = match unit.trim().to_ascii_uppercase().as_str() {
        "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        _ => 1.0,
    };
    (number.parse::<f64>().unwrap_or_default() * factor) as u64
}

/// The cells of each row of the tables in a page, and the addresses of the links in it.
fn rows(page: &str) -> Vec<(Vec<String>, Vec<String>)> {
    let page = Html::parse_document(page);
    let (Ok(row), Ok(cell), Ok(link)) = (
        Selector::parse("table tr"),
        Selector::parse("td"),
        Selector::parse("a[href]"),
    ) else {
        return Vec::new();
    };
    page.select(&row)
        .map(|row| {
            let cells = row.select(&cell).map(|cell| {
                let text: String = cell.text().collect();
                text.split_whitespace().collect::<Vec<_>>().join(" ")
            });
            let links = row.select(&link).filter_map(|link| link.attr("href"));
            (cells.collect(), links.map(str::to_owned).collect())
        })
        .collect()
}

fn parse_apps(page: &str) -> Vec<CloudApp> {
    let app = |(cells, links): (Vec<String>, Vec<String>)| {
        let id = links.iter().find_map(|link| {
            let id = link.split("appid=").nth(1)?;
            id.split('&').next()?.parse().ok()
        })?;
        let [name, files, bytes, ..] = &cells[..] else {
            return None;
        };
        Some(CloudApp {
            id,
            name: name.clone(),
            files: files.replace(',', "").parse().unwrap_or_default(),
            size: size(bytes),
        })
    };
    rows(page).into_iter().filter_map(app).collect()
}

fn parse_files(page: &str) -> Vec<CloudFile> {
    let file = |(cells, links): (Vec<String>, Vec<String>)| {
        let [folder, name, bytes, written, ..] = &cells[..] else {
            return None;
        };
        let name = match folder.as_str() {
            "" => name.clone(),
            folder => format!("{folder}/{name}"),
        };
        Some(CloudFile {
            name,
            size: size(bytes),
            written: written.clone(),
            url: links
                .into_iter()
                .find(|link| link.starts_with("https://"))?,
        })
    };
    rows(page).into_iter().filter_map(file).collect()
}

async fn page(
    web: &WebClient,
    login: &WebLogin,
    path: &str,
    query: &[(&str, &str)],
) -> Result<String> {
    let body = web
        .get_own(login, &format!("{PAGE}{path}"), query, MAX_PAGE)
        .await?;
    let page = String::from_utf8_lossy(&body).into_owned();
    if !page.contains("remotestorage") {
        return Err(CommunityError::Response(
            "the page of the cloud looks different",
        ));
    }
    Ok(page)
}

/// Apps that have files in the cloud.
pub async fn apps(web: &WebClient, login: &WebLogin) -> Result<Vec<CloudApp>> {
    let page = page(web, login, "/", &[("l", "english")]).await?;
    let mut apps = parse_apps(&page);
    apps.sort_by_key(|app| std::cmp::Reverse(app.size));
    Ok(apps)
}

pub async fn files(web: &WebClient, login: &WebLogin, app_id: u32) -> Result<Vec<CloudFile>> {
    /// Rows per page.
    const COUNT: usize = 50;
    let app_id = app_id.to_string();
    let mut files: Vec<CloudFile> = Vec::new();
    loop {
        let index = files.len().to_string();
        let query = [
            ("appid", app_id.as_str()),
            ("index", index.as_str()),
            ("l", "english"),
        ];
        let page = page(web, login, "app/", &query).await?;
        let found = parse_files(&page);
        let new = found.iter().filter(|file| !files.contains(file)).count();
        files.extend(found);
        if new < COUNT {
            files.dedup();
            return Ok(files);
        }
    }
}

/// Where a file is stored below a folder. Names such as `%WinMyDocuments%a/b` become folders.
fn local_path(name: &str) -> Option<PathBuf> {
    let mut path = PathBuf::new();
    for part in name
        .split(['/', '\\'])
        .filter(|part| !matches!(*part, "" | "."))
    {
        let part: String = part
            .chars()
            .map(|c| {
                if "<>:\"|?*%".contains(c) || c.is_control() {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let part = part.trim_end_matches(['.', ' ']);
        let mut parts = Path::new(part).components();
        match (parts.next(), parts.next()) {
            (Some(Component::Normal(name)), None) => path.push(name),
            _ => return None,
        }
    }
    (path != PathBuf::new()).then_some(path)
}

/// Copies all cloud files of an app into `folder`, which must not exist yet. Returns how many
/// were copied.
pub async fn download(
    web: &WebClient,
    login: &WebLogin,
    app_id: u32,
    folder: &Path,
) -> Result<usize> {
    let io = |path: &Path| {
        let path = path.to_owned();
        move |source| CommunityError::Io { path, source }
    };
    let files = files(web, login, app_id).await?;
    if let Some(parent) = folder.parent() {
        fs::create_dir_all(parent).await.map_err(io(parent))?;
    }
    fs::create_dir(folder).await.map_err(io(folder))?;
    let mut copied = 0;
    for file in files {
        let Some(relative) = local_path(&file.name) else {
            continue;
        };
        // The address itself allows the download, so no login goes along.
        let data = web.get(&file.url, &[], MAX_FILE).await?;
        let path = folder.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).await.map_err(io(parent))?;
        }
        fs::write(&path, data).await.map_err(io(&path))?;
        copied += 1;
    }
    Ok(copied)
}

// --- Collections --------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Collection {
    pub name: String,
    pub apps: Vec<u32>,
}

#[derive(Deserialize)]
struct RawCollection {
    #[serde(default)]
    name: String,
    #[serde(default)]
    added: Vec<u32>,
    #[serde(default)]
    removed: Vec<u32>,
}

/// Collections of the official client. Those that fill themselves by rules only contain what was
/// added by hand.
pub async fn collections(session: &CmSession) -> Result<Vec<Collection>> {
    /// Where the official client keeps the library's settings.
    const NAMESPACE: u32 = 1;
    let version = Fields::default()
        .with_number(1, NAMESPACE)
        .with_number(2, 0_u32);
    let request = Fields::default().with_message(1, &version);
    let response = session.call_raw::<DownloadConfig>(request).await?;
    Ok(parse_collections(&response))
}

fn parse_collections(response: &Fields) -> Vec<Collection> {
    let mut collections = Vec::new();
    for entry in response
        .messages(1)
        .flat_map(|data| data.messages(3).collect::<Vec<_>>())
    {
        if entry.flag(2) || !entry.text(1).starts_with("user-collections.") {
            continue;
        }
        let Ok(raw) = serde_json::from_str::<RawCollection>(&entry.text(3)) else {
            continue;
        };
        let mut apps = raw.added;
        apps.retain(|app| !raw.removed.contains(app));
        if !raw.name.is_empty() && !apps.is_empty() {
            let name = raw.name;
            collections.push(Collection { name, apps });
        }
    }
    collections.sort_by_cached_key(|collection| collection.name.to_lowercase());
    collections
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_names_stay_in_the_folder() {
        let path = |name| local_path(name).map(|path| path.to_string_lossy().replace('\\', "/"));
        assert_eq!(
            path("%WinMyDocuments%saves/1.sav").as_deref(),
            Some("_WinMyDocuments_saves/1.sav")
        );
        assert_eq!(path(r"a\b.txt").as_deref(), Some("a/b.txt"));
        assert_eq!(path("C:/x").as_deref(), Some("C_/x"));
        for bad in ["", "/", "../x", "a/../../x"] {
            assert_eq!(path(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_pages_of_the_cloud_are_read() {
        let page = r#"<table class="accountTable"><thead><tr><th>Game</th></tr></thead><tbody>
            <tr><td> Stardew  Valley </td><td>1,006</td><td>3.2 MB</td>
              <td><a href="https://store.steampowered.com/account/remotestorageapp/?appid=413150">Show</a></td></tr>
            </tbody></table>"#;
        let expected = CloudApp {
            id: 413150,
            name: "Stardew Valley".into(),
            files: 1006,
            size: 3_200_000,
        };
        assert_eq!(parse_apps(page), [expected]);
        let page = r#"<table><tr><td>%AppData%</td><td>a/save.xml</td><td>12.5 KB</td><td>1 Jan @ 1:00pm</td>
              <td><a href="https://cloud.example/x?sig=secret">Download</a></td></tr>
            <tr><td></td><td>gone.xml</td><td>1 B</td><td>now</td><td></td></tr></table>"#;
        let files = parse_files(page);
        assert_eq!(files.len(), 1);
        assert_eq!(
            (files[0].name.as_str(), files[0].size),
            ("%AppData%/a/save.xml", 12_500)
        );
        assert!(!format!("{files:?}").contains("secret"));
    }

    #[test]
    fn collections_are_read() {
        let entry = |key: &str, value: &str, deleted: bool| {
            Fields::default()
                .with_text(1, key)
                .with_number(2, deleted)
                .with_text(3, value)
        };
        let data = Fields::default()
            .with_message(
                3,
                &entry(
                    "user-collections.a",
                    r#"{"name":"Co-op","added":[1,2],"removed":[2]}"#,
                    false,
                ),
            )
            .with_message(
                3,
                &entry("user-collections.b", r#"{"name":"Old","added":[1]}"#, true),
            )
            .with_message(3, &entry("other", "{}", false))
            .with_message(3, &entry("user-collections.c", "torn", false));
        let found = parse_collections(&Fields::default().with_message(1, &data));
        assert_eq!(
            found,
            [Collection {
                name: "Co-op".into(),
                apps: vec![1]
            }]
        );
    }
}
