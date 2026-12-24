//! Keeping credentials out of logs.
//!
//! Two layers: [`Redacted`] makes it impossible to print a wrapped value by accident, and
//! [`scrub`] masks token-shaped text in already formatted log lines, as a safety net for
//! messages produced by third-party crates.

use std::borrow::Cow;
use std::fmt;

/// Hides its content from `Debug` and `Display`.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Redacted<T>(pub T);

impl<T> fmt::Debug for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl<T> fmt::Display for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

const MASK: &str = "[REDACTED]";

/// Query or form keys whose values are always masked.
const SENSITIVE_KEYS: &[&str] = &[
    "access_token",
    "refresh_token",
    "encrypted_password",
    "password",
    "guard_data",
    "token",
    "steamloginsecure",
    "authorization",
    "sessionid",
    "cookie",
    "depot_key",
];

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'%' | b'+' | b'/')
}

/// A JWT is three base64url parts separated by dots, the first of which starts with `ey`
/// (the encoding of `{"`).
fn looks_like_jwt(word: &str) -> bool {
    // Steam prefixes cookie-style tokens with the Steam ID and `%7C%7C`.
    let word = word.rsplit("%7C").next().unwrap_or(word);
    word.starts_with("ey") && word.len() > 20 && word.matches('.').count() >= 2
}

/// Masks JWTs and `key=value` / `key: value` pairs with a sensitive key.
pub fn scrub(line: &str) -> Cow<'_, str> {
    let bytes = line.as_bytes();
    let mut out: Option<String> = None;
    let mut copied = 0;
    let mut pos = 0;
    let mut mask_next = false;

    while pos < bytes.len() {
        if !is_token_byte(bytes[pos]) {
            pos += 1;
            continue;
        }
        let start = pos;
        while pos < bytes.len() && is_token_byte(bytes[pos]) {
            pos += 1;
        }
        // Token bytes are ASCII, so `start..pos` always lies on character boundaries.
        let word = &line[start..pos];
        if mask_next || looks_like_jwt(word) {
            let buf = out.get_or_insert_with(|| String::with_capacity(line.len()));
            buf.push_str(&line[copied..start]);
            buf.push_str(MASK);
            copied = pos;
            mask_next = false;
            continue;
        }
        let rest = line[pos..].trim_start_matches(['"', '\'']);
        mask_next = SENSITIVE_KEYS.iter().any(|k| word.eq_ignore_ascii_case(k))
            && rest.starts_with(['=', ':']);
    }

    match out {
        Some(mut buf) => {
            buf.push_str(&line[copied..]);
            Cow::Owned(buf)
        }
        None => Cow::Borrowed(line),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapper_never_prints_its_content() {
        let secret = Redacted("hunter2");
        assert_eq!(format!("{secret:?} {secret}"), "[REDACTED] [REDACTED]");
    }

    #[test]
    fn jwt_is_masked_anywhere() {
        let line = "logon with eyAidHlwIjogIkpXVCIg.eyJzdWIiOiI3NiJ9.c2lnbmF0dXJl done";
        assert_eq!(scrub(line), "logon with [REDACTED] done");
    }

    #[test]
    fn sensitive_pairs_are_masked() {
        assert_eq!(
            scrub("password=abc user=bob"),
            "password=[REDACTED] user=bob"
        );
        assert_eq!(
            scrub(r#"{"refresh_token": "abc", "n": 1}"#),
            r#"{"refresh_token": "[REDACTED]", "n": 1}"#
        );
    }

    #[test]
    fn cookies_and_keys_are_masked() {
        assert_eq!(
            scrub("steamLoginSecure=7656%7C%7Cabc; depot_key: 00ff"),
            "steamLoginSecure=[REDACTED]; depot_key: [REDACTED]"
        );
    }

    #[test]
    fn ordinary_lines_are_untouched() {
        for line in [
            "depot 1006 chunk 3/9",
            "",
            "token refreshed",
            "žluťoučký kůň",
        ] {
            assert!(matches!(scrub(line), Cow::Borrowed(l) if l == line));
        }
    }
}
