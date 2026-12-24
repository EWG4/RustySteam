//! Chunks: up to 1 MiB of file content, named after the SHA-1 of the plain data.

use crate::compression::decompress;
use crate::crypto::DepotKey;
use crate::error::{CdnError, Result};
use sha1::{Digest, Sha1};
use std::fmt;
use std::str::FromStr;

/// SHA-1 of a chunk's plain content, which doubles as its name on the content servers.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChunkId(pub [u8; 20]);

impl ChunkId {
    pub fn of(content: &[u8]) -> Self {
        Self(Sha1::digest(content).into())
    }
}

impl fmt::Display for ChunkId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for ChunkId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for ChunkId {
    type Err = CdnError;

    fn from_str(text: &str) -> Result<Self> {
        let digits = text.as_bytes();
        if digits.len() != 40 {
            return Err(CdnError::Checksum);
        }
        let nibble = |digit: u8| char::from(digit).to_digit(16).ok_or(CdnError::Checksum);
        let mut id = [0; 20];
        for (byte, [high, low]) in id.iter_mut().zip(digits.as_chunks().0) {
            *byte = (nibble(*high)? << 4 | nibble(*low)?) as u8;
        }
        Ok(Self(id))
    }
}

/// Decrypts, unpacks and verifies a chunk as received from a content server.
///
/// CPU-bound: call it on a worker thread.
pub fn decode(raw: &[u8], key: &DepotKey, id: ChunkId, expected: usize) -> Result<Vec<u8>> {
    let plain = decompress(&key.decrypt(raw)?, expected)?;
    if ChunkId::of(&plain) != id {
        return Err(CdnError::Checksum);
    }
    Ok(plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compression::tests::{pack_vsz, pack_vz, pack_zip};
    use crate::crypto::tests::{encrypt, key};

    #[test]
    fn decodes_and_verifies() -> Result<()> {
        let plain = b"content ".repeat(500);
        let id = ChunkId::of(&plain);
        for pack in [pack_vsz, pack_vz, pack_zip] {
            assert_eq!(
                decode(&encrypt(&pack(&plain)), &key(), id, plain.len())?,
                plain
            );
        }
        let other = b"tampered".repeat(500);
        assert!(matches!(
            decode(&encrypt(&pack_vsz(&other)), &key(), id, plain.len()),
            Err(CdnError::Checksum)
        ));
        Ok(())
    }

    #[test]
    fn ids_round_trip_through_text() -> Result<()> {
        let id = ChunkId::of(b"abc");
        assert_eq!(id.to_string(), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(id.to_string().parse::<ChunkId>()?, id);
        for bad in ["", "a999", &"g".repeat(40), &"é".repeat(20)] {
            assert!(bad.parse::<ChunkId>().is_err());
        }
        Ok(())
    }
}
