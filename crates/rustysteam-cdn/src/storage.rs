//! Files on disk: staging, resuming and atomic completion.
//!
//! A file is assembled in `<target>/.rustysteam/<depot>-<manifest>/` and moved to its final place
//! only after its SHA-1 matched, so a file in the install folder is never half written. A
//! journal records which chunks have been stored. It is only a hint: should it be wrong after a
//! crash, the file's checksum fails and its chunks are fetched again.
//!
//! All functions block.

use crate::chunk::ChunkId;
use crate::error::{CdnError, Result};
use crate::manifest::{Manifest, ManifestFile, STAGING_DIR};
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use tokio_util::sync::CancellationToken;
use tracing::debug;

/// What an earlier run or an older version has left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    /// In place and verified.
    Complete,
    /// Staged; journalled chunks can be reused.
    Resumable,
    /// Has to be downloaded from scratch.
    New,
}

#[derive(Debug)]
pub struct Storage {
    target: PathBuf,
    staging: PathBuf,
    journal: Mutex<File>,
}

/// Result of [`Storage::prepare`].
#[derive(Debug)]
pub struct Prepared {
    pub storage: Storage,
    /// One entry per manifest file.
    pub files: Vec<FileStatus>,
    pub journal: HashSet<ChunkId>,
}

impl Storage {
    /// Creates folders, checks existing files and allocates the missing ones.
    pub fn prepare(
        manifest: &Manifest,
        target: &Path,
        cancel: &CancellationToken,
    ) -> Result<Prepared> {
        let staging = target
            .join(STAGING_DIR)
            .join(format!("{}-{}", manifest.depot_id, manifest.id));
        create_dir(&staging)?;
        for directory in &manifest.directories {
            create_dir(&target.join(directory))?;
        }
        let journal_path = staging.join("journal");
        let known = read_journal(&journal_path).map_err(CdnError::io(&journal_path))?;
        let mut journal = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&journal_path)
            .map_err(CdnError::io(&journal_path))?;
        // Separates a line torn by a crash from what is written next.
        journal
            .write_all(b"\n")
            .map_err(CdnError::io(&journal_path))?;

        let storage = Self {
            target: target.to_owned(),
            staging,
            journal: Mutex::new(journal),
        };
        let mut files = Vec::with_capacity(manifest.files.len());
        for (index, file) in manifest.files.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(CdnError::Cancelled);
            }
            files.push(storage.prepare_file(index, file, cancel)?);
        }
        let journal = storage.salvage(manifest, &mut files, known, cancel)?;
        debug!(
            depot = manifest.depot_id,
            complete = files.iter().filter(|s| **s == FileStatus::Complete).count(),
            resumable = files
                .iter()
                .filter(|s| **s == FileStatus::Resumable)
                .count(),
            total = files.len(),
            "prepared download"
        );
        Ok(Prepared {
            storage,
            files,
            journal,
        })
    }

    fn prepare_file(
        &self,
        index: usize,
        file: &ManifestFile,
        cancel: &CancellationToken,
    ) -> Result<FileStatus> {
        let final_path = self.target.join(&file.path);
        if verify(&final_path, file, cancel)? {
            return Ok(FileStatus::Complete);
        }
        let staged = self.staged_path(index);
        if fs::metadata(&staged).is_ok_and(|meta| meta.len() == file.size) {
            return Ok(FileStatus::Resumable);
        }
        let handle = File::create(&staged).map_err(CdnError::io(&staged))?;
        handle.set_len(file.size).map_err(CdnError::io(&staged))?;
        Ok(FileStatus::New)
    }

    /// Copies intact chunks of damaged or outdated files into their staged replacements, so that
    /// only the rest has to be fetched. Returns the chunks that are stored in every place.
    fn salvage(
        &self,
        manifest: &Manifest,
        files: &mut [FileStatus],
        known: HashSet<ChunkId>,
        cancel: &CancellationToken,
    ) -> Result<HashSet<ChunkId>> {
        let mut stored = HashMap::new();
        for (index, file) in manifest.files.iter().enumerate() {
            let mut intact = HashSet::new();
            match files[index] {
                FileStatus::Complete => continue,
                FileStatus::Resumable => {}
                FileStatus::New => {
                    intact = self.copy_intact(index, file, cancel)?;
                    if !intact.is_empty() {
                        files[index] = FileStatus::Resumable;
                    }
                }
            }
            let salvaged = !intact.is_empty();
            for chunk in &file.chunks {
                let here = if salvaged {
                    intact.contains(&chunk.offset)
                } else {
                    files[index] == FileStatus::Resumable && known.contains(&chunk.id)
                };
                *stored.entry(chunk.id).or_insert(true) &= here;
            }
        }
        let stored: HashSet<_> = stored
            .into_iter()
            .filter_map(|(id, everywhere)| everywhere.then_some(id))
            .collect();
        self.forget(known.difference(&stored).copied())?;
        let new: String = stored
            .difference(&known)
            .map(|id| format!("{id}\n"))
            .collect();
        self.log(&new)?;
        Ok(stored)
    }

    /// Returns the offsets of the chunks that were taken from the file in place.
    fn copy_intact(
        &self,
        index: usize,
        file: &ManifestFile,
        cancel: &CancellationToken,
    ) -> Result<HashSet<u64>> {
        let path = self.target.join(&file.path);
        let mut intact = HashSet::new();
        let Ok(mut old) = File::open(&path) else {
            return Ok(intact);
        };
        let old_size = match old.metadata() {
            Ok(meta) if meta.is_file() => meta.len(),
            _ => return Ok(intact),
        };
        let staged = self.staged_path(index);
        let mut new = OpenOptions::new()
            .write(true)
            .open(&staged)
            .map_err(CdnError::io(&staged))?;
        let mut data = Vec::new();
        for chunk in &file.chunks {
            if cancel.is_cancelled() {
                return Err(CdnError::Cancelled);
            }
            if chunk.offset + u64::from(chunk.size) > old_size {
                break;
            }
            data.resize(chunk.size as usize, 0);
            old.seek(SeekFrom::Start(chunk.offset))
                .and_then(|_| old.read_exact(&mut data))
                .map_err(CdnError::io(&path))?;
            if ChunkId::of(&data) == chunk.id {
                new.seek(SeekFrom::Start(chunk.offset))
                    .and_then(|_| new.write_all(&data))
                    .map_err(CdnError::io(&staged))?;
                intact.insert(chunk.offset);
            }
        }
        Ok(intact)
    }

    /// Staged files are numbered: that avoids creating a second folder tree.
    fn staged_path(&self, index: usize) -> PathBuf {
        self.staging.join(format!("{index}.part"))
    }

    /// Writes a chunk to all places where it occurs, then records it in the journal.
    pub fn store(&self, id: ChunkId, data: &[u8], places: &[(usize, u64)]) -> Result<()> {
        for (index, offset) in places {
            let path = self.staged_path(*index);
            let write = || -> io::Result<()> {
                let mut file = OpenOptions::new().write(true).open(&path)?;
                file.seek(SeekFrom::Start(*offset))?;
                file.write_all(data)
            };
            write().map_err(CdnError::io(&path))?;
        }
        self.log(&format!("{id}\n"))
    }

    /// Takes chunks back out of the journal.
    pub fn forget(&self, ids: impl Iterator<Item = ChunkId>) -> Result<()> {
        self.log(&ids.map(|id| format!("-{id}\n")).collect::<String>())
    }

    fn log(&self, text: &str) -> Result<()> {
        let mut journal = self.journal.lock().unwrap_or_else(PoisonError::into_inner);
        journal
            .write_all(text.as_bytes())
            .map_err(CdnError::io(self.staging.join("journal")))
    }

    /// Verifies a staged file and moves it into place. Returns `false` if it is damaged.
    pub fn finish_file(
        &self,
        index: usize,
        file: &ManifestFile,
        cancel: &CancellationToken,
    ) -> Result<bool> {
        let staged = self.staged_path(index);
        if !verify(&staged, file, cancel)? {
            return Ok(false);
        }
        let handle = OpenOptions::new()
            .write(true)
            .open(&staged)
            .map_err(CdnError::io(&staged))?;
        handle.sync_all().map_err(CdnError::io(&staged))?;
        drop(handle);
        if file.executable {
            make_executable(&staged).map_err(CdnError::io(&staged))?;
        }
        let final_path = self.target.join(&file.path);
        if let Some(parent) = final_path.parent() {
            create_dir(parent)?;
        }
        fs::rename(&staged, &final_path).map_err(CdnError::io(&final_path))?;
        Ok(true)
    }

    /// Removes the staging folder of a completed download.
    pub fn clean_up(self) -> Result<()> {
        drop(self.journal);
        fs::remove_dir_all(&self.staging).map_err(CdnError::io(&self.staging))?;
        // Fails, as intended, while another depot is still being staged there.
        let _ = fs::remove_dir(self.target.join(STAGING_DIR));
        Ok(())
    }
}

fn create_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path).map_err(CdnError::io(path))
}

#[cfg(unix)]
fn make_executable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> io::Result<()> {
    Ok(())
}

/// Whether `path` exists with the size and SHA-1 from the manifest.
fn verify(path: &Path, expected: &ManifestFile, cancel: &CancellationToken) -> Result<bool> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        // Windows reports a folder of that name as "permission denied"; the later rename will
        // then fail with a proper message.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            ) =>
        {
            return Ok(false);
        }
        Err(error) => return Err(CdnError::io(path)(error)),
    };
    let meta = file.metadata().map_err(CdnError::io(path))?;
    if !meta.is_file() || meta.len() != expected.size {
        return Ok(false);
    }
    if expected.size == 0 {
        return Ok(true);
    }
    let mut hasher = Sha1::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        if cancel.is_cancelled() {
            return Err(CdnError::Cancelled);
        }
        match file.read(&mut buffer).map_err(CdnError::io(path))? {
            0 => break,
            count => hasher.update(&buffer[..count]),
        }
    }
    let actual: [u8; 20] = hasher.finalize().into();
    Ok(actual == expected.sha)
}

/// Lines are `<chunk>` for a stored and `-<chunk>` for a discarded chunk; others are ignored.
fn read_journal(path: &Path) -> io::Result<HashSet<ChunkId>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(HashSet::new()),
        Err(error) => return Err(error),
    };
    let mut known = HashSet::new();
    for line in BufReader::new(file).split(b'\n') {
        let line = line?;
        let text = String::from_utf8_lossy(&line);
        match text.strip_prefix('-') {
            Some(id) => {
                if let Ok(id) = id.parse() {
                    known.remove(&id);
                }
            }
            None => {
                if let Ok(id) = text.parse() {
                    known.insert(id);
                }
            }
        }
    }
    Ok(known)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_ignores_torn_lines() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("journal");
        assert!(read_journal(&path)?.is_empty());
        let [a, b, c] = [b"a", b"b", b"c"].map(|data| ChunkId::of(data));
        let torn = &c.to_string()[..17];
        fs::write(&path, format!("\n{a}\n{b}\n-{a}\n{torn}\n{c}\n{torn}"))?;
        assert_eq!(read_journal(&path)?, HashSet::from([b, c]));
        Ok(())
    }
}
