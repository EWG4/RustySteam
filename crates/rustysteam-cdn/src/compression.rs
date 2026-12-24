//! The three containers SteamPipe uses for chunks: `VZ` (LZMA), `VSZ` (Zstandard) and ZIP.

use crate::error::{CdnError, Result};
use lzma_rs::decompress::{Options, UnpackedSize};
use std::io::{Cursor, Read};

/// Larger dictionaries than this are not used by Steam and are refused.
const LZMA_MEMORY_LIMIT: usize = 64 << 20;

fn failed(reason: impl ToString) -> CdnError {
    CdnError::Decompress(reason.to_string())
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*data.get(offset..)?.first_chunk()?))
}

/// Unpacks `data`, which must yield exactly `expected` bytes.
///
/// The expected size comes from the manifest and also bounds the memory used, so a malicious
/// server cannot make the client inflate a decompression bomb.
pub fn decompress(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    let output = match data {
        [b'V', b'Z', b'a', ..] => vz(data, expected)?,
        [b'V', b'S', b'Z', b'a', ..] => vsz(data, expected)?,
        [b'P', b'K', 3, 4, ..] => zip_entry(data, expected)?,
        _ => return Err(failed("unknown container")),
    };
    if output.len() != expected {
        return Err(failed("unexpected size"));
    }
    Ok(output)
}

/// `"VZa" | u32 | LZMA properties (5) | LZMA stream | u32 CRC | u32 size | "zv"`
fn vz(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    const HEADER: usize = 7;
    const FOOTER: usize = 10;
    let body_end = data
        .len()
        .checked_sub(FOOTER)
        .filter(|end| *end > HEADER)
        .ok_or_else(|| failed("VZ data is truncated"))?;
    let footer = &data[body_end..];
    if !footer.ends_with(b"zv") {
        return Err(failed("VZ footer is missing"));
    }
    check_size(u32_at(footer, 4), expected)?;

    let options = Options {
        unpacked_size: UnpackedSize::UseProvided(Some(expected as u64)),
        memlimit: Some(LZMA_MEMORY_LIMIT),
        allow_incomplete: false,
    };
    let mut output = Vec::with_capacity(expected);
    lzma_rs::lzma_decompress_with_options(
        &mut Cursor::new(&data[HEADER..body_end]),
        &mut output,
        &options,
    )
    .map_err(|error| failed(format!("{error:?}")))?;
    check_crc(&output, u32_at(footer, 0))?;
    Ok(output)
}

/// `"VSZa" | u32 CRC | Zstandard frame | u32 CRC | u32 size | u32 | "zsv"`
fn vsz(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    const HEADER: usize = 8;
    const FOOTER: usize = 15;
    let body_end = data
        .len()
        .checked_sub(FOOTER)
        .filter(|end| *end > HEADER)
        .ok_or_else(|| failed("VSZ data is truncated"))?;
    let footer = &data[body_end..];
    if !footer.ends_with(b"zsv") {
        return Err(failed("VSZ footer is missing"));
    }
    check_size(u32_at(footer, 4), expected)?;
    let output = zstd::bulk::decompress(&data[HEADER..body_end], expected).map_err(failed)?;
    check_crc(&output, u32_at(footer, 0))?;
    Ok(output)
}

fn check_size(stored: Option<u32>, expected: usize) -> Result<()> {
    if stored.map(|size| size as usize) == Some(expected) {
        Ok(())
    } else {
        Err(failed("size differs from the manifest"))
    }
}

fn check_crc(output: &[u8], stored: Option<u32>) -> Result<()> {
    if stored == Some(crc32fast::hash(output)) {
        Ok(())
    } else {
        Err(CdnError::Checksum)
    }
}

/// Unpacks the only entry of a ZIP archive, reading at most `limit` bytes.
pub fn zip_entry(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(failed)?;
    let entry = archive.by_index(0).map_err(failed)?;
    let mut output = Vec::new();
    entry
        .take(limit as u64 + 1)
        .read_to_end(&mut output)
        .map_err(failed)?;
    if output.len() > limit {
        return Err(CdnError::TooLarge);
    }
    Ok(output)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    pub(crate) fn pack_vsz(plain: &[u8]) -> Vec<u8> {
        let crc = crc32fast::hash(plain).to_le_bytes();
        let mut data = b"VSZa".to_vec();
        data.extend(crc);
        data.extend(zstd::bulk::compress(plain, 3).unwrap());
        data.extend(crc);
        data.extend((plain.len() as u32).to_le_bytes());
        data.extend([0; 4]);
        data.extend(b"zsv");
        data
    }

    pub(crate) fn pack_vz(plain: &[u8]) -> Vec<u8> {
        let options = lzma_rs::compress::Options {
            unpacked_size: lzma_rs::compress::UnpackedSize::SkipWritingToHeader,
        };
        let crc = crc32fast::hash(plain).to_le_bytes();
        let mut data = b"VZa".to_vec();
        data.extend(crc);
        lzma_rs::lzma_compress_with_options(&mut Cursor::new(plain), &mut data, &options).unwrap();
        data.extend(crc);
        data.extend((plain.len() as u32).to_le_bytes());
        data.extend(b"zv");
        data
    }

    pub(crate) fn pack_zip(plain: &[u8]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file("z", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(plain).unwrap();
        writer.finish().unwrap().into_inner()
    }

    fn sample() -> Vec<u8> {
        (0..50_000u32).flat_map(|i| (i / 7).to_le_bytes()).collect()
    }

    #[test]
    fn all_containers_round_trip() -> Result<()> {
        let plain = sample();
        for pack in [pack_vsz, pack_vz, pack_zip] {
            assert_eq!(decompress(&pack(&plain), plain.len())?, plain);
        }
        Ok(())
    }

    #[test]
    fn wrong_sizes_are_rejected() {
        let plain = sample();
        for pack in [pack_vsz, pack_vz, pack_zip] {
            assert!(decompress(&pack(&plain), plain.len() - 1).is_err());
            assert!(decompress(&pack(&plain), plain.len() + 1).is_err());
        }
    }

    #[test]
    fn damage_is_detected() {
        let plain = sample();
        for pack in [pack_vsz, pack_vz] {
            let mut data = pack(&plain);
            let footer_crc = data.len() - if data[1] == b'S' { 15 } else { 10 };
            data[footer_crc] ^= 1;
            assert!(matches!(
                decompress(&data, plain.len()),
                Err(CdnError::Checksum)
            ));
            for len in [0, 3, 8, 12, data.len() - 1] {
                assert!(decompress(&data[..len], plain.len()).is_err());
            }
        }
        assert!(decompress(b"????????", 8).is_err());
    }
}
