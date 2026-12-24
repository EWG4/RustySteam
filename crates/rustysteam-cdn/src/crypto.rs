//! Depot encryption: AES-256-CBC with PKCS#7 padding, preceded by the ECB-encrypted IV.

use crate::error::{CdnError, Result};
use aes::Aes256;
use aes::cipher::block_padding::Pkcs7;
use aes::cipher::{BlockCipherDecrypt, BlockModeDecrypt, KeyInit, KeyIvInit};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use std::fmt;
use zeroize::{Zeroize, ZeroizeOnDrop};

const BLOCK: usize = 16;

/// The decryption key of a depot.
///
/// Cannot be printed, serialized or read back, and is wiped from memory when dropped. Outside
/// this crate there is no way to construct one, so keys can only come from Steam.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct DepotKey([u8; 32]);

impl DepotKey {
    pub(crate) fn from_slice(bytes: &[u8]) -> Option<Self> {
        Some(Self(bytes.try_into().ok()?))
    }

    /// Decrypts a chunk or file name.
    pub(crate) fn decrypt(&self, data: &[u8]) -> Result<Vec<u8>> {
        let (iv, body) = data.split_first_chunk::<BLOCK>().ok_or(CdnError::Decrypt)?;
        let key = (&self.0).into();
        let mut iv = (*iv).into();
        Aes256::new(key).decrypt_block(&mut iv);
        cbc::Decryptor::<Aes256>::new(key, &iv)
            .decrypt_padded_vec::<Pkcs7>(body)
            .map_err(|_| CdnError::Decrypt)
    }

    /// Decrypts a base64 encoded, NUL-terminated file name.
    pub(crate) fn decrypt_name(&self, name: &str) -> Result<String> {
        let compact: String = name.split_ascii_whitespace().collect();
        let encrypted = BASE64_STANDARD
            .decode(compact)
            .map_err(|_| CdnError::Decrypt)?;
        let mut plain = self.decrypt(&encrypted)?;
        while plain.last() == Some(&0) {
            plain.pop();
        }
        String::from_utf8(plain).map_err(|_| CdnError::Decrypt)
    }
}

impl fmt::Debug for DepotKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DepotKey([REDACTED])")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use aes::cipher::{BlockCipherEncrypt, BlockModeEncrypt};

    pub(crate) const KEY: [u8; 32] = [7; 32];

    pub(crate) fn key() -> DepotKey {
        DepotKey(KEY)
    }

    pub(crate) fn encrypt(plain: &[u8]) -> Vec<u8> {
        let iv = [3u8; BLOCK];
        let mut head = iv.into();
        Aes256::new(&KEY.into()).encrypt_block(&mut head);
        let body = cbc::Encryptor::<Aes256>::new(&KEY.into(), &iv.into())
            .encrypt_padded_vec::<Pkcs7>(plain);
        [head.as_slice(), &body].concat()
    }

    #[test]
    fn decrypts_what_was_encrypted() -> Result<()> {
        for len in [0, 1, 15, 16, 17, 1000] {
            let plain = vec![0xAB; len];
            assert_eq!(key().decrypt(&encrypt(&plain))?, plain);
        }
        Ok(())
    }

    #[test]
    fn names_lose_padding_and_line_breaks() -> Result<()> {
        let mut encoded = BASE64_STANDARD.encode(encrypt(b"bin\\game.exe\0"));
        encoded.insert(10, '\n');
        assert_eq!(key().decrypt_name(&encoded)?, "bin\\game.exe");
        assert!(key().decrypt_name("not base64!").is_err());
        Ok(())
    }

    #[test]
    fn garbage_is_an_error() {
        for data in [&[][..], &[0; 15], &[0; 16], &[0; 40]] {
            assert!(key().decrypt(data).is_err());
        }
    }

    #[test]
    fn keys_are_not_printable() {
        assert_eq!(format!("{:?}", key()), "DepotKey([REDACTED])");
        assert!(DepotKey::from_slice(&[0; 16]).is_none());
    }
}
