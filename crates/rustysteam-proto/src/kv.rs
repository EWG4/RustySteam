//! Valve KeyValues ("VDF"), text and binary.
//!
//! The text parser reads `libraryfolders.vdf`, `appmanifest_*.acf` and PICS app info. The
//! binary parser reads PICS package info. Both produce the same [`Object`] tree. Order and
//! duplicate keys are preserved and lookups ignore ASCII case, as in Valve's own parser.

use crate::error::{ProtoError, Result};
use std::str::FromStr;

/// Nesting beyond this is rejected, so hostile input cannot exhaust the stack.
const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Text(String),
    Object(Object),
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Text(text) => Some(text),
            Value::Object(_) => None,
        }
    }

    pub fn as_object(&self) -> Option<&Object> {
        match self {
            Value::Object(object) => Some(object),
            Value::Text(_) => None,
        }
    }
}

/// An ordered list of key/value pairs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Object {
    entries: Vec<(String, Value)>,
}

impl Object {
    /// First value with this key, ignoring ASCII case.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        self.get(key)?.as_str()
    }

    pub fn object(&self, key: &str) -> Option<&Object> {
        self.get(key)?.as_object()
    }

    /// Follows a chain of nested objects.
    pub fn path(&self, keys: &[&str]) -> Option<&Object> {
        keys.iter().try_fold(self, |object, key| object.object(key))
    }

    /// Text value parsed into `T`; `None` when missing or malformed.
    pub fn parsed<T: FromStr>(&self, key: &str) -> Option<T> {
        self.text(key)?.trim().parse().ok()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// Children whose key is a number, such as app and depot tables.
    pub fn numbered(&self) -> impl Iterator<Item = (u32, &Value)> {
        self.iter().filter_map(|(k, v)| Some((k.parse().ok()?, v)))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn push(&mut self, key: String, value: Value) {
        self.entries.push((key, value));
    }
}

#[derive(Debug, PartialEq)]
enum Token {
    Text(String),
    Open,
    Close,
    Condition,
}

struct Lexer<'a> {
    input: &'a str,
    pos: usize,
    line: usize,
}

impl Lexer<'_> {
    fn error(&self, reason: &'static str) -> ProtoError {
        ProtoError::KvText {
            line: self.line,
            reason,
        }
    }

    fn peek(&self) -> Option<char> {
        self.input[self.pos..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        if c == '\n' {
            self.line += 1;
        }
        Some(c)
    }

    fn skip_trivia(&mut self) {
        while let Some(c) = self.peek() {
            if c.is_whitespace() || c == '\0' {
                self.bump();
            } else if self.input[self.pos..].starts_with("//") {
                while self.peek().is_some_and(|c| c != '\n') {
                    self.bump();
                }
            } else {
                break;
            }
        }
    }

    fn next(&mut self) -> Result<Option<Token>> {
        self.skip_trivia();
        let Some(c) = self.peek() else {
            return Ok(None);
        };
        let token = match c {
            '{' => {
                self.bump();
                Token::Open
            }
            '}' => {
                self.bump();
                Token::Close
            }
            '"' => Token::Text(self.quoted()?),
            '[' => {
                while let Some(c) = self.bump() {
                    if c == ']' {
                        return Ok(Some(Token::Condition));
                    }
                    if c == '\n' {
                        break;
                    }
                }
                return Err(self.error("unterminated condition"));
            }
            _ => Token::Text(self.bare()),
        };
        Ok(Some(token))
    }

    fn quoted(&mut self) -> Result<String> {
        let opened_on = self.line;
        self.bump();
        let mut text = String::new();
        loop {
            match self.bump() {
                Some('"') => return Ok(text),
                Some('\\') => match self.bump() {
                    Some('n') => text.push('\n'),
                    Some('t') => text.push('\t'),
                    Some(c @ ('"' | '\\')) => text.push(c),
                    // Not an escape Valve knows; hand-edited files contain raw Windows paths.
                    Some(c) => {
                        text.push('\\');
                        text.push(c);
                    }
                    None => break,
                },
                Some(c) => text.push(c),
                None => break,
            }
        }
        Err(ProtoError::KvText {
            line: opened_on,
            reason: "unterminated string",
        })
    }

    fn bare(&mut self) -> String {
        let start = self.pos;
        while self
            .peek()
            .is_some_and(|c| !c.is_whitespace() && !matches!(c, '{' | '}' | '"' | '\0'))
        {
            self.bump();
        }
        self.input[start..self.pos].to_owned()
    }
}

/// Parses a text KeyValues document. The returned object holds the root key.
pub fn parse_text(input: &str) -> Result<Object> {
    let mut lexer = Lexer {
        input: input.strip_prefix('\u{feff}').unwrap_or(input),
        pos: 0,
        line: 1,
    };
    let root = parse_text_object(&mut lexer, 0)?;
    if root.is_empty() {
        return Err(lexer.error("document is empty"));
    }
    Ok(root)
}

fn parse_text_object(lexer: &mut Lexer<'_>, depth: usize) -> Result<Object> {
    if depth > MAX_DEPTH {
        return Err(lexer.error("nesting is too deep"));
    }
    let mut object = Object::default();
    loop {
        let key = match lexer.next()? {
            Some(Token::Text(key)) => key,
            Some(Token::Condition) => continue,
            Some(Token::Close) if depth > 0 => return Ok(object),
            Some(Token::Close) => return Err(lexer.error("unexpected closing brace")),
            Some(Token::Open) => return Err(lexer.error("object without a key")),
            None if depth == 0 => return Ok(object),
            None => return Err(lexer.error("missing closing brace")),
        };
        let mut token = lexer.next()?;
        while token == Some(Token::Condition) {
            token = lexer.next()?;
        }
        let value = match token {
            Some(Token::Text(text)) => Value::Text(text),
            Some(Token::Open) => Value::Object(parse_text_object(lexer, depth + 1)?),
            _ => return Err(lexer.error("key without a value")),
        };
        object.push(key, value);
    }
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn error(&self, reason: &'static str) -> ProtoError {
        ProtoError::KvBinary {
            offset: self.pos,
            reason,
        }
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let bytes = self
            .data
            .get(self.pos..)
            .and_then(|rest| rest.first_chunk::<N>())
            .ok_or_else(|| self.error("unexpected end of data"))?;
        self.pos += N;
        Ok(*bytes)
    }

    fn cstring(&mut self) -> Result<String> {
        let rest: &'a [u8] = self.data.get(self.pos..).unwrap_or_default();
        let len = rest
            .iter()
            .position(|b| *b == 0)
            .ok_or_else(|| self.error("unterminated string"))?;
        self.pos += len + 1;
        Ok(String::from_utf8_lossy(&rest[..len]).into_owned())
    }
}

/// Parses a binary KeyValues document. Numbers are converted to their decimal text form.
pub fn parse_binary(data: &[u8]) -> Result<Object> {
    let mut cursor = Cursor { data, pos: 0 };
    parse_binary_object(&mut cursor, 0)
}

fn parse_binary_object(cursor: &mut Cursor<'_>, depth: usize) -> Result<Object> {
    if depth > MAX_DEPTH {
        return Err(cursor.error("nesting is too deep"));
    }
    let mut object = Object::default();
    loop {
        if depth == 0 && cursor.pos == cursor.data.len() {
            return Ok(object);
        }
        let [kind] = cursor.array::<1>()?;
        if kind == 8 {
            return Ok(object);
        }
        let key = cursor.cstring()?;
        let value = match kind {
            0 => Value::Object(parse_binary_object(cursor, depth + 1)?),
            1 => Value::Text(cursor.cstring()?),
            // 32-bit integer, pointer and colour share a representation.
            2 | 4 | 6 => Value::Text(i32::from_le_bytes(cursor.array()?).to_string()),
            3 => Value::Text(f32::from_le_bytes(cursor.array()?).to_string()),
            7 => Value::Text(u64::from_le_bytes(cursor.array()?).to_string()),
            10 => Value::Text(i64::from_le_bytes(cursor.array()?).to_string()),
            _ => return Err(cursor.error("unknown value type")),
        };
        object.push(key, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_text() -> Result<()> {
        let doc = parse_text(
            r#"
            // a comment
            "Root"
            {
                "path"  "C:\\Games\\Steam"   // trailing comment
                bare    value
                "quote" "say \"hi\""
                "Apps"  { "440" "123" "570" "456" }
                "win"   "only" [$WIN32]
                "empty" ""
            }
            "#,
        )?;
        let root = doc.object("root").unwrap();
        assert_eq!(root.text("PATH"), Some(r"C:\Games\Steam"));
        assert_eq!(root.text("bare"), Some("value"));
        assert_eq!(root.text("quote"), Some(r#"say "hi""#));
        assert_eq!(root.text("win"), Some("only"));
        assert_eq!(root.text("empty"), Some(""));
        assert_eq!(
            doc.path(&["root", "apps"]).unwrap().parsed("570"),
            Some(456)
        );
        let ids: Vec<u32> = root
            .object("apps")
            .unwrap()
            .numbered()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(ids, [440, 570]);
        Ok(())
    }

    #[test]
    fn unknown_escapes_are_literal() -> Result<()> {
        let doc = parse_text(r#""k" "D:\Games\SteamLibrary""#)?;
        assert_eq!(doc.text("k"), Some(r"D:\Games\SteamLibrary"));
        Ok(())
    }

    #[test]
    fn tolerates_bom_and_trailing_nul() -> Result<()> {
        assert_eq!(
            parse_text("\u{feff}\"a\" { \"b\" \"c\" }\n\0")?
                .path(&["a"])
                .unwrap()
                .text("b"),
            Some("c")
        );
        Ok(())
    }

    #[test]
    fn rejects_malformed_text() {
        for (input, line) in [
            ("", 1),
            ("\"a\"", 1),
            ("\"a\" {\n\"b\" \"c\"", 2),
            ("}", 1),
            ("{ }", 1),
            ("\n\n\"unterminated", 3),
            ("\"a\" { \"b\" }", 1),
            ("\"a\" \"b\" [$WIN", 1),
        ] {
            match parse_text(input) {
                Err(ProtoError::KvText { line: got, .. }) => assert_eq!(got, line, "{input:?}"),
                other => panic!("{input:?} gave {other:?}"),
            }
        }
    }

    #[test]
    fn rejects_excessive_nesting() {
        assert!(parse_text(&"\"a\" {".repeat(10_000)).is_err());
        assert!(parse_binary(&b"\0a\0".repeat(10_000)).is_err());
    }

    #[test]
    fn parses_binary() -> Result<()> {
        let mut data = Vec::new();
        data.extend_from_slice(b"\x000\0");
        data.extend_from_slice(b"\x02packageid\0\x2a\0\0\0");
        data.extend_from_slice(b"\x01name\0Test\0");
        data.extend_from_slice(b"\x07gid\0\xff\xff\xff\xff\xff\xff\xff\xff");
        data.extend_from_slice(b"\x00appids\0\x020\0\x0a\0\0\0\x08");
        data.extend_from_slice(b"\x08\x08");
        let root = parse_binary(&data)?;
        let package = root.object("0").unwrap();
        assert_eq!(package.parsed("packageid"), Some(42));
        assert_eq!(package.text("name"), Some("Test"));
        assert_eq!(package.parsed("gid"), Some(u64::MAX));
        assert_eq!(package.object("appids").unwrap().parsed("0"), Some(10));
        Ok(())
    }

    #[test]
    fn rejects_malformed_binary() {
        for data in [&b"\x02key\0\x01"[..], b"\x01key", b"\x63key\0", b"\0a\0"] {
            assert!(
                matches!(parse_binary(data), Err(ProtoError::KvBinary { .. })),
                "{data:?}"
            );
        }
    }
}
