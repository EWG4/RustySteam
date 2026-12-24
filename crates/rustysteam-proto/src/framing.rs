//! Framing helpers for the places where Steam wraps protobuf in something else.
//!
//! CM packet framing itself is done by `steam-vent`. What is left is the depot manifest
//! container and the `input_protobuf_encoded` envelope of the Web API.

use crate::error::{ProtoError, Result};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use steam_vent_proto::protobuf::Message;

/// One `magic | length | body` section of a depot manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Section<'a> {
    pub magic: u32,
    pub body: &'a [u8],
}

/// Iterates over the sections of a depot manifest until `end_magic`.
///
/// Running out of input before the end marker is an error: a truncated manifest must never be
/// mistaken for a complete one.
#[derive(Debug)]
pub struct Sections<'a> {
    rest: &'a [u8],
    end_magic: u32,
    done: bool,
}

impl<'a> Sections<'a> {
    pub fn new(data: &'a [u8], end_magic: u32) -> Self {
        Self {
            rest: data,
            end_magic,
            done: false,
        }
    }

    fn read_u32(&mut self) -> Result<u32> {
        let (head, tail) = self
            .rest
            .split_first_chunk::<4>()
            .ok_or(ProtoError::Frame("section header is truncated"))?;
        self.rest = tail;
        Ok(u32::from_le_bytes(*head))
    }

    fn read_section(&mut self) -> Result<Option<Section<'a>>> {
        let magic = self.read_u32()?;
        if magic == self.end_magic {
            return Ok(None);
        }
        let len = self.read_u32()? as usize;
        if len > self.rest.len() {
            return Err(ProtoError::Frame("section body is truncated"));
        }
        let (body, tail) = self.rest.split_at(len);
        self.rest = tail;
        Ok(Some(Section { magic, body }))
    }
}

impl<'a> Iterator for Sections<'a> {
    type Item = Result<Section<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let item = self.read_section().transpose();
        self.done = !matches!(item, Some(Ok(_)));
        item
    }
}

/// Appends a section to `out`. The inverse of [`Sections`].
pub fn write_section(out: &mut Vec<u8>, magic: u32, body: &[u8]) -> Result<()> {
    let len = u32::try_from(body.len()).map_err(|_| ProtoError::Frame("section is too large"))?;
    out.extend_from_slice(&magic.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(body);
    Ok(())
}

/// Encodes a request for the `input_protobuf_encoded` Web API parameter.
pub fn encode_web_request<M: Message>(message: &M) -> Result<String> {
    Ok(BASE64_STANDARD.encode(message.write_to_bytes()?))
}

/// Decodes the body of a protobuf Web API response.
pub fn decode_web_response<M: Message>(body: &[u8]) -> Result<M> {
    Ok(M::parse_from_bytes(body)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use steam_vent_proto::steammessages_auth_steamclient::CAuthentication_PollAuthSessionStatus_Request as Poll;

    const END: u32 = 0xEEEE_EEEE;

    #[test]
    fn sections_round_trip() -> Result<()> {
        let mut data = Vec::new();
        write_section(&mut data, 1, b"abc")?;
        write_section(&mut data, 2, b"")?;
        data.extend_from_slice(&END.to_le_bytes());
        data.extend_from_slice(b"trailing bytes are ignored");

        let sections: Vec<_> = Sections::new(&data, END).collect::<Result<_>>()?;
        assert_eq!(sections.len(), 2);
        assert_eq!((sections[0].magic, sections[0].body), (1, &b"abc"[..]));
        assert_eq!((sections[1].magic, sections[1].body), (2, &b""[..]));
        Ok(())
    }

    #[test]
    fn truncation_is_reported_once() -> Result<()> {
        let mut data = Vec::new();
        write_section(&mut data, 1, b"abcdef")?;

        // Missing end marker.
        let items: Vec<_> = Sections::new(&data, END).collect();
        assert_eq!(items.len(), 2);
        assert!(items[0].is_ok() && items[1].is_err());

        // Body cut short.
        let items: Vec<_> = Sections::new(&data[..10], END).collect();
        assert_eq!(items.len(), 1);
        assert!(items[0].is_err());
        Ok(())
    }

    #[test]
    fn web_envelope_round_trips() -> Result<()> {
        let request = Poll {
            client_id: Some(42),
            request_id: Some(vec![1, 2, 3]),
            ..Poll::default()
        };
        let encoded = encode_web_request(&request)?;
        let decoded: Poll = decode_web_response(&BASE64_STANDARD.decode(encoded)?)?;
        assert_eq!(decoded, request);
        Ok(())
    }
}
