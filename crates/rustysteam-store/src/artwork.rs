//! Pictures: covers, banners, screenshots and avatars.
//!
//! Sources, in order: the official client's artwork cache (read-only), this program's own
//! cache, and Steam's picture servers.

use crate::client::StoreClient;
use crate::error::{Result, StoreError};
use image::ImageReader;
use image::imageops::FilterType;
use sha1::{Digest, Sha1};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tokio::task::spawn_blocking;
use tracing::debug;

const ASSETS: &str = "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps";
const MAX_CACHE_BYTES: u64 = 256 << 20;
const MAX_SIDE: u32 = 8192;
/// For apps without artwork Steam serves a plain picture of a kilobyte or two.
const MIN_BYTES: usize = 4000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArtworkKind {
    /// Upright, 2:3.
    Cover,
    /// Small landscape banner.
    Header,
    /// Wide background.
    Hero,
    /// The name as the publisher writes it, on a transparent background.
    Logo,
}

impl ArtworkKind {
    /// Names in the official client's cache, best first, and on the server.
    fn names(self) -> (&'static [&'static str], &'static str) {
        match self {
            Self::Cover => (
                &["library_600x900.jpg", "library_capsule.jpg"],
                "library_600x900.jpg",
            ),
            Self::Header => (&["library_header.jpg", "header.jpg"], "header.jpg"),
            Self::Hero => (&["library_hero.jpg"], "library_hero.jpg"),
            Self::Logo => (&["logo.png", "library_logo.png"], "logo.png"),
        }
    }

    /// Pictures are reduced to this width, which keeps texture memory small.
    fn width(self) -> u32 {
        match self {
            Self::Cover => 300,
            Self::Header => 460,
            Self::Hero => 1280,
            Self::Logo => 480,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Artwork {
    App {
        id: u32,
        kind: ArtworkKind,
        /// Address below the app's artwork folder, if it is not the usual one.
        path: Option<String>,
    },
    /// A picture named by the store, reduced to the given width.
    Url(String, u32),
    /// Avatar, by the hash Steam sends with a persona.
    Avatar(String),
}

/// Decoded, ready to be uploaded as a texture.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}x{})", self.width, self.height)
    }
}

#[derive(Debug, Clone)]
pub struct ArtworkCache {
    client: StoreClient,
    folder: PathBuf,
    /// `appcache/librarycache` of the official client.
    steam_cache: Option<PathBuf>,
}

impl ArtworkCache {
    pub fn new(client: StoreClient, folder: PathBuf, steam_root: Option<&Path>) -> Self {
        Self {
            client,
            folder,
            steam_cache: steam_root.map(|root| root.join("appcache").join("librarycache")),
        }
    }

    pub async fn load(&self, artwork: &Artwork) -> Result<Picture> {
        let (url, width) = match artwork {
            Artwork::App { id, kind, path } => {
                if let Some(cache) = self.steam_cache.clone() {
                    let (id, kind) = (*id, *kind);
                    let local = spawn_blocking(move || {
                        let path = find_local(&cache.join(id.to_string()), kind.names().0)?;
                        decode(&fs::read(path).ok()?, kind.width()).ok()
                    });
                    if let Some(picture) = local.await? {
                        return Ok(picture);
                    }
                }
                let name = path.as_deref().unwrap_or(kind.names().1);
                (format!("{ASSETS}/{id}/{name}"), kind.width())
            }
            Artwork::Url(url, width) => (url.clone(), *width),
            Artwork::Avatar(hash) => {
                if hash.len() != 40 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(StoreError::NoPicture);
                }
                let url = format!("https://avatars.steamstatic.com/{hash}_medium.jpg");
                (url, 64)
            }
        };
        let path = self.folder.join(file_name(&url));
        let cached = {
            let path = path.clone();
            spawn_blocking(move || decode(&fs::read(path).ok()?, width).ok()).await?
        };
        if let Some(picture) = cached {
            return Ok(picture);
        }
        let bytes = self.client.picture(&url).await?;
        if matches!(artwork, Artwork::App { .. }) && bytes.len() < MIN_BYTES {
            return Err(StoreError::NoPicture);
        }
        spawn_blocking(move || {
            let picture = decode(&bytes, width)?;
            if let Err(error) = store(&path, &bytes) {
                debug!(%error, "could not cache a picture");
            }
            Ok(picture)
        })
        .await?
    }

    /// Deletes the oldest pictures once the cache has grown too large. Blocks.
    pub fn trim(&self) {
        trim(&self.folder, MAX_CACHE_BYTES);
    }
}

/// Without the query, which only holds a time stamp of the last change.
fn file_name(url: &str) -> String {
    let address = url.split('?').next().unwrap_or(url);
    let hash: [u8; 20] = Sha1::digest(address).into();
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Newer artwork is stored one folder deeper, named after its content.
fn find_local(folder: &Path, names: &[&str]) -> Option<PathBuf> {
    let subfolders: Vec<_> = fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    names.iter().find_map(|name| {
        std::iter::once(folder)
            .chain(subfolders.iter().map(PathBuf::as_path))
            .map(|parent| parent.join(name))
            .find(|path| path.is_file())
    })
}

fn decode(bytes: &[u8], width: u32) -> Result<Picture> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(image::ImageError::IoError)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    reader.limits(limits);
    let mut picture = reader.decode()?;
    if picture.width() > width {
        let height = (picture.height() * width / picture.width()).max(1);
        picture = picture.resize_exact(width, height, FilterType::Triangle);
    }
    let picture = picture.into_rgba8();
    Ok(Picture {
        width: picture.width() as usize,
        height: picture.height() as usize,
        rgba: picture.into_raw(),
    })
}

fn store(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, bytes)?;
    fs::rename(temporary, path)
}

fn trim(folder: &Path, limit: u64) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok().filter(|meta| meta.is_file())?;
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            Some((modified, meta.len(), entry.path()))
        })
        .collect();
    files.sort();
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    for (_, size, path) in files {
        if total <= limit {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image::RgbImage::new(width, height)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn pictures_are_reduced_but_never_enlarged() -> Result<()> {
        let size = |picture: Picture| (picture.width, picture.height, picture.rgba.len());
        assert_eq!(
            size(decode(&png(600, 900), 300)?),
            (300, 450, 300 * 450 * 4)
        );
        assert_eq!(size(decode(&png(100, 50), 300)?), (100, 50, 100 * 50 * 4));
        assert!(decode(b"not a picture", 300).is_err());
        Ok(())
    }

    #[test]
    fn local_artwork_is_found_in_both_layouts() {
        let dir = tempfile::tempdir().unwrap();
        let names = ArtworkKind::Cover.names().0;
        assert_eq!(find_local(dir.path(), names), None);
        let nested = dir.path().join("5efba8");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("library_capsule.jpg"), b"x").unwrap();
        assert_eq!(
            find_local(dir.path(), names),
            Some(nested.join("library_capsule.jpg"))
        );
        let direct = dir.path().join("library_600x900.jpg");
        fs::write(&direct, b"x").unwrap();
        assert_eq!(find_local(dir.path(), names), Some(direct));
    }

    #[test]
    fn cache_names_ignore_the_time_stamp() {
        assert_eq!(
            file_name("https://a/b.jpg?t=1"),
            file_name("https://a/b.jpg?t=2")
        );
        assert_ne!(file_name("https://a/b.jpg"), file_name("https://a/c.jpg"));
    }

    #[test]
    fn trimming_respects_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a", "b", "c"] {
            fs::write(dir.path().join(name), [0; 100]).unwrap();
        }
        trim(dir.path(), 300);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
        trim(dir.path(), 150);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
