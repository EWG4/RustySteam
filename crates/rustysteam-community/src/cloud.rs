//! Files in the Steam Cloud, and collections made in the official client.
//!
//! Only reads: saves are copied to a folder of the user's choice, never written back.

use crate::error::{CommunityError, Result};
use crate::web::{WebClient, read};
use rustysteam_proto::messages::steammessages_cloud_steamclient::{
    CCloud_ClientFileDownload_Request, CCloud_EnumerateUserApps_Request,
    CCloud_EnumerateUserFiles_Request,
};
use rustysteam_proto::raw::Fields;
use rustysteam_proto::{CmSession, methods};
use serde::Deserialize;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};

methods! {
    DownloadConfig = "CloudConfigStore.Download#1";
}

const MAX_FILE: usize = 1 << 30;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloudApp {
    pub id: u32,
    pub files: u32,
    pub size: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloudFile {
    pub name: String,
    pub size: u64,
    pub time: u64,
}

/// Apps that have files in the cloud.
pub async fn apps(session: &CmSession) -> Result<Vec<CloudApp>> {
    let request = CCloud_EnumerateUserApps_Request::default();
    let response = session.call(request).await?;
    let apps = response.apps.iter().map(|app| CloudApp {
        id: app.appid(),
        files: u32::try_from(app.totalcount()).unwrap_or_default(),
        size: u64::try_from(app.totalsize()).unwrap_or_default(),
    });
    let mut apps: Vec<_> = apps.filter(|app| app.files > 0).collect();
    apps.sort_by_key(|app| std::cmp::Reverse(app.size));
    Ok(apps)
}

pub async fn files(session: &CmSession, app_id: u32) -> Result<Vec<CloudFile>> {
    const COUNT: u32 = 500;
    let mut files = Vec::new();
    loop {
        let request = CCloud_EnumerateUserFiles_Request {
            appid: Some(app_id),
            extended_details: Some(false),
            count: Some(COUNT),
            start_index: u32::try_from(files.len()).ok(),
            ..Default::default()
        };
        let response = session.call(request).await?;
        let received = response.files.len();
        files.extend(response.files.iter().map(|file| CloudFile {
            name: file.filename().to_owned(),
            size: file.file_size().into(),
            time: file.timestamp(),
        }));
        if received == 0 || files.len() >= response.total_files() as usize {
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

/// Some files are packed in a ZIP archive with a single entry.
fn unpack(data: Vec<u8>, size: u64) -> Result<Vec<u8>> {
    if !data.starts_with(b"PK\x03\x04") || data.len() as u64 == size {
        return Ok(data);
    }
    let damaged = || CommunityError::Response("a cloud file is damaged");
    let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|_| damaged())?;
    let entry = archive.by_index(0).map_err(|_| damaged())?;
    let mut plain = Vec::new();
    // One byte more, to notice when there is too much.
    let limit = size.min(MAX_FILE as u64) + 1;
    entry
        .take(limit)
        .read_to_end(&mut plain)
        .map_err(|_| damaged())?;
    if plain.len() as u64 != size {
        return Err(damaged());
    }
    Ok(plain)
}

/// Copies all cloud files of an app into `folder`, which must not exist yet. Returns how many
/// were copied.
pub async fn download(
    session: &CmSession,
    web: &WebClient,
    app_id: u32,
    folder: &Path,
) -> Result<usize> {
    let io = |path: &Path| {
        let path = path.to_owned();
        move |source| CommunityError::Io { path, source }
    };
    let files = files(session, app_id).await?;
    if let Some(parent) = folder.parent() {
        fs::create_dir_all(parent).map_err(io(parent))?;
    }
    fs::create_dir(folder).map_err(io(folder))?;
    let mut copied = 0;
    for file in files {
        let Some(relative) = local_path(&file.name) else {
            continue;
        };
        let request = CCloud_ClientFileDownload_Request {
            appid: Some(app_id),
            filename: Some(file.name.clone()),
            realm: Some(1),
            ..Default::default()
        };
        let source = session.call(request).await?;
        if source.encrypted() || source.url_host().is_empty() {
            continue;
        }
        let url = format!("https://{}{}", source.url_host(), source.url_path());
        let mut request = web.http.get(url);
        for header in &source.request_headers {
            request = request.header(header.name(), header.value());
        }
        let data = read(request.send().await?, MAX_FILE).await?;
        let data = unpack(data, source.raw_file_size().into())?;
        let path = folder.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io(parent))?;
        }
        fs::write(&path, data).map_err(io(&path))?;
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
    fn packed_files_are_unpacked() {
        use std::io::Write;
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file("z", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"save game").unwrap();
        let packed = writer.finish().unwrap().into_inner();
        assert_eq!(unpack(packed.clone(), 9).unwrap(), b"save game");
        assert!(unpack(packed.clone(), 5).is_err(), "too long");
        assert_eq!(unpack(packed.clone(), packed.len() as u64).unwrap(), packed);
        assert_eq!(unpack(b"plain".to_vec(), 5).unwrap(), b"plain");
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
