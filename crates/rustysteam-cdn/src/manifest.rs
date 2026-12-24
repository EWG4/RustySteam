//! Depot manifests: the list of files and the chunks they consist of.

use crate::chunk::ChunkId;
use crate::crypto::DepotKey;
use crate::error::{CdnError, Result};
use rustysteam_proto::framing::Sections;
use rustysteam_proto::messages::content_manifest::{
    ContentManifestMetadata, ContentManifestPayload, content_manifest_payload::FileMapping,
};
use rustysteam_proto::protobuf::Message;
use std::collections::HashSet;
use std::path::PathBuf;

const PAYLOAD: u32 = 0x71F6_17D0;
const METADATA: u32 = 0x1F48_12BE;
const END: u32 = 0x32C4_15AB;

const FLAG_EXECUTABLE: u32 = 0x20;
const FLAG_DIRECTORY: u32 = 0x40;
const FLAG_SYMLINK: u32 = 0x200;

/// Steam cuts files into 1 MiB chunks. Anything far beyond that is not a real manifest.
const MAX_CHUNK: u32 = 32 << 20;

/// Name of the folder in which downloads are staged; no manifest may write there.
pub const STAGING_DIR: &str = ".rustysteam";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkRef {
    pub id: ChunkId,
    pub offset: u64,
    pub size: u32,
    /// Size on the content server.
    pub packed_size: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestFile {
    /// Relative path, checked to stay inside the install folder.
    pub path: PathBuf,
    pub size: u64,
    pub sha: [u8; 20],
    pub executable: bool,
    pub chunks: Vec<ChunkRef>,
}

#[derive(Debug, Clone, Default)]
pub struct Manifest {
    pub depot_id: u32,
    pub id: u64,
    pub directories: Vec<PathBuf>,
    pub files: Vec<ManifestFile>,
    /// Symbolic links, which this client does not create.
    pub skipped_links: usize,
}

impl Manifest {
    /// Decodes a manifest, decrypting file names if necessary.
    pub fn parse(data: &[u8], key: &DepotKey) -> Result<Self> {
        let mut payload = None;
        let mut metadata = None;
        for section in Sections::new(data, END) {
            let section = section?;
            match section.magic {
                PAYLOAD => {
                    let message = ContentManifestPayload::parse_from_bytes(section.body);
                    payload = Some(message.map_err(rustysteam_proto::ProtoError::from)?);
                }
                METADATA => {
                    let message = ContentManifestMetadata::parse_from_bytes(section.body);
                    metadata = Some(message.map_err(rustysteam_proto::ProtoError::from)?);
                }
                // The signature can only be checked with Valve's key, others are unknown.
                _ => {}
            }
        }
        let payload = payload.ok_or(CdnError::Manifest("payload is missing"))?;
        let metadata = metadata.ok_or(CdnError::Manifest("metadata is missing"))?;
        let name_key = metadata.filenames_encrypted().then_some(key);
        Self::from_messages(&payload, &metadata, name_key)
    }

    fn from_messages(
        payload: &ContentManifestPayload,
        metadata: &ContentManifestMetadata,
        name_key: Option<&DepotKey>,
    ) -> Result<Self> {
        let mut manifest = Self {
            depot_id: metadata.depot_id(),
            id: metadata.gid_manifest(),
            ..Self::default()
        };
        let mut seen = HashSet::with_capacity(payload.mappings.len());
        for mapping in &payload.mappings {
            let path = match name_key {
                Some(key) => safe_path(&key.decrypt_name(mapping.filename())?)?,
                None => safe_path(mapping.filename())?,
            };
            if mapping.flags() & FLAG_DIRECTORY != 0 {
                manifest.directories.push(path);
                continue;
            }
            if mapping.flags() & FLAG_SYMLINK != 0 || !mapping.linktarget().is_empty() {
                manifest.skipped_links += 1;
                continue;
            }
            let identity = path.to_string_lossy();
            let identity = if cfg!(windows) {
                identity.to_lowercase()
            } else {
                identity.into_owned()
            };
            if !seen.insert(identity) {
                return Err(CdnError::Manifest("two files have the same path"));
            }
            manifest.files.push(ManifestFile {
                path,
                size: mapping.size(),
                sha: match mapping.sha_content().try_into() {
                    Ok(sha) => sha,
                    Err(_) if mapping.size() == 0 => [0; 20],
                    Err(_) => return Err(CdnError::Manifest("a file has no checksum")),
                },
                executable: mapping.flags() & FLAG_EXECUTABLE != 0,
                chunks: chunks(mapping)?,
            });
        }
        Ok(manifest)
    }

    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|file| file.size).sum()
    }
}

/// The chunks of a file in order, checked to cover it exactly.
fn chunks(mapping: &FileMapping) -> Result<Vec<ChunkRef>> {
    let mut chunks = mapping
        .chunks
        .iter()
        .map(|chunk| {
            let size = chunk.cb_original();
            if size == 0 || size > MAX_CHUNK || chunk.cb_compressed() > MAX_CHUNK {
                return Err(CdnError::Manifest("chunk size is out of range"));
            }
            let id = chunk
                .sha()
                .try_into()
                .map_err(|_| CdnError::Manifest("chunk ID is malformed"))?;
            Ok(ChunkRef {
                id: ChunkId(id),
                offset: chunk.offset(),
                size,
                packed_size: chunk.cb_compressed(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    chunks.sort_by_key(|chunk| chunk.offset);
    let end = chunks.iter().try_fold(0u64, |end, chunk| {
        (chunk.offset == end).then(|| end + u64::from(chunk.size))
    });
    if end != Some(mapping.size()) {
        return Err(CdnError::Manifest("chunks do not cover the file"));
    }
    Ok(chunks)
}

/// Turns a name from a manifest into a relative path that cannot leave the install folder,
/// touch the staging folder, or address a Windows device or alternate data stream.
fn safe_path(name: &str) -> Result<PathBuf> {
    let mut path = PathBuf::new();
    for (index, part) in name.split(['/', '\\']).enumerate() {
        let stem = part.split('.').next().unwrap_or(part).trim_end();
        let is_device = ["con", "prn", "aux", "nul"]
            .iter()
            .any(|device| stem.eq_ignore_ascii_case(device))
            || (stem.len() == 4
                && stem.is_char_boundary(3)
                && (stem[..3].eq_ignore_ascii_case("com")
                    || stem[..3].eq_ignore_ascii_case("lpt"))
                && stem.ends_with(|c: char| c.is_ascii_digit()));
        let is_unsafe = part.is_empty()
            || part == "."
            || part == ".."
            || part.contains(|c: char| {
                c.is_control() || matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*')
            })
            || (cfg!(windows) && (is_device || part.ends_with(['.', ' '])))
            || (index == 0 && part.eq_ignore_ascii_case(STAGING_DIR));
        if is_unsafe {
            return Err(CdnError::UnsafePath);
        }
        path.push(part);
    }
    Ok(path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::crypto::tests::{encrypt, key};
    use base64::Engine;
    use base64::prelude::BASE64_STANDARD;
    use rustysteam_proto::framing::write_section;
    use rustysteam_proto::messages::content_manifest::content_manifest_payload::file_mapping::ChunkData;
    use sha1::{Digest, Sha1};

    /// Describes a file cut into pieces of `chunk_size`.
    pub(crate) fn mapping(name: &str, content: &[u8], chunk_size: usize) -> FileMapping {
        let mut offset = 0;
        FileMapping {
            filename: Some(name.into()),
            size: Some(content.len() as u64),
            sha_content: Some(Sha1::digest(content).to_vec()),
            chunks: content
                .chunks(chunk_size)
                .map(|piece| {
                    let chunk = ChunkData {
                        sha: Some(ChunkId::of(piece).0.to_vec()),
                        offset: Some(offset),
                        cb_original: Some(piece.len() as u32),
                        cb_compressed: Some(piece.len() as u32),
                        ..Default::default()
                    };
                    offset += piece.len() as u64;
                    chunk
                })
                .collect(),
            ..Default::default()
        }
    }

    pub(crate) fn serialize(mappings: Vec<FileMapping>, encrypted: bool) -> Vec<u8> {
        let payload = ContentManifestPayload {
            mappings,
            ..Default::default()
        };
        let metadata = ContentManifestMetadata {
            depot_id: Some(1006),
            gid_manifest: Some(99),
            filenames_encrypted: Some(encrypted),
            ..Default::default()
        };
        let mut data = Vec::new();
        write_section(&mut data, PAYLOAD, &payload.write_to_bytes().unwrap()).unwrap();
        write_section(&mut data, METADATA, &metadata.write_to_bytes().unwrap()).unwrap();
        write_section(&mut data, 0x1B81_B817, b"").unwrap();
        data.extend(END.to_le_bytes());
        data
    }

    fn directory(name: &str) -> FileMapping {
        FileMapping {
            filename: Some(name.into()),
            flags: Some(FLAG_DIRECTORY),
            ..Default::default()
        }
    }

    #[test]
    fn parses_plain_and_encrypted_names() -> Result<()> {
        for encrypted in [false, true] {
            let name = |plain: &str| match encrypted {
                true => BASE64_STANDARD.encode(encrypt(format!("{plain}\0").as_bytes())),
                false => plain.to_owned(),
            };
            let data = serialize(
                vec![
                    directory(&name("bin")),
                    mapping(&name(r"bin\game.exe"), b"0123456789", 4),
                    mapping(&name("empty"), b"", 4),
                ],
                encrypted,
            );
            let manifest = Manifest::parse(&data, &key())?;
            assert_eq!((manifest.depot_id, manifest.id), (1006, 99));
            assert_eq!(manifest.directories, [PathBuf::from("bin")]);
            assert_eq!(
                manifest.files[0].path,
                PathBuf::from("bin").join("game.exe")
            );
            assert_eq!(manifest.files[0].chunks.len(), 3);
            assert_eq!(manifest.files[0].chunks[2].offset, 8);
            assert_eq!(manifest.total_size(), 10);
        }
        Ok(())
    }

    #[test]
    fn truncated_manifests_are_rejected() {
        let data = serialize(vec![mapping("a", b"abc", 2)], false);
        for len in [0, 4, 20, data.len() - 4] {
            assert!(Manifest::parse(&data[..len], &key()).is_err());
        }
    }

    #[test]
    fn inconsistent_chunks_are_rejected() {
        let good = mapping("a", b"abcdef", 2);
        let broken: [fn(&mut FileMapping); 5] = [
            |file| file.size = Some(7),
            |file| file.chunks[1].offset = Some(1),
            |file| file.chunks[1].cb_original = Some(u32::MAX),
            |file| file.chunks[1].sha = Some(vec![1, 2]),
            |file| file.sha_content = None,
        ];
        for damage in broken {
            let mut file = good.clone();
            damage(&mut file);
            assert!(Manifest::parse(&serialize(vec![file], false), &key()).is_err());
        }
        let twice = vec![good.clone(), good];
        assert!(Manifest::parse(&serialize(twice, false), &key()).is_err());
    }

    #[test]
    fn links_are_skipped() -> Result<()> {
        let mut link = mapping("link", b"", 1);
        link.linktarget = Some("../../etc/passwd".into());
        let manifest = Manifest::parse(&serialize(vec![link], false), &key())?;
        assert_eq!((manifest.files.len(), manifest.skipped_links), (0, 1));
        Ok(())
    }

    #[test]
    fn paths_cannot_escape() {
        for name in [
            "",
            "..",
            "../a",
            r"a\..\..\b",
            "/etc/passwd",
            r"\\server\share",
            r"C:\Windows",
            "C:a",
            "a/./b",
            "a//b",
            "a:stream",
            ".rustysteam/x",
            ".RUSTYSTEAM",
            "a\0b",
        ] {
            assert!(safe_path(name).is_err(), "{name:?}");
        }
        if cfg!(windows) {
            for name in ["NUL", "dir/com1.txt", "aux.h", "name.", "name "] {
                assert!(safe_path(name).is_err(), "{name:?}");
            }
        }
        for name in [
            "a",
            r"a\b\c.txt",
            "a/..b",
            "console.txt",
            "common",
            "žž/é.txt",
            "x/.rustysteam",
        ] {
            assert!(safe_path(name).is_ok(), "{name:?}");
        }
    }
}
