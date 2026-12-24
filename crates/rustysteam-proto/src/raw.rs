//! Service calls for which no message types exist.
//!
//! Requests are put together field by field, and answers are read the same way. The numbers are
//! those of the fields in Steam's own definitions.

use protobuf::{CodedInputStream, CodedOutputStream, Message, SpecialFields, UnknownValueRef};
use std::fmt;
use std::io::{Read, Write};
use std::marker::PhantomData;
use steam_vent_proto::{RpcMessage, protobuf};

/// Names a method, such as `Player.GetNicknameList#1`.
pub trait Method: Send + Sync + 'static {
    const NAME: &'static str;
}

/// The fields of a message.
#[derive(Clone, Default, PartialEq)]
pub struct Fields(SpecialFields);

impl Fields {
    pub fn parse(bytes: &[u8]) -> protobuf::Result<Self> {
        let mut fields = Self::default();
        fields.merge(&mut CodedInputStream::from_bytes(bytes))?;
        Ok(fields)
    }

    fn merge(&mut self, input: &mut CodedInputStream<'_>) -> protobuf::Result<()> {
        while let Some(tag) = input.read_raw_tag_or_eof()? {
            protobuf::rt::read_unknown_or_skip_group(tag, input, self.0.mut_unknown_fields())?;
        }
        Ok(())
    }

    #[must_use]
    pub fn with_number(mut self, field: u32, value: impl Into<u64>) -> Self {
        self.0.mut_unknown_fields().add_varint(field, value.into());
        self
    }

    #[must_use]
    pub fn with_fixed64(mut self, field: u32, value: u64) -> Self {
        self.0.mut_unknown_fields().add_fixed64(field, value);
        self
    }

    #[must_use]
    pub fn with_text(self, field: u32, value: &str) -> Self {
        self.with_bytes(field, value.as_bytes().to_vec())
    }

    #[must_use]
    pub fn with_bytes(mut self, field: u32, value: Vec<u8>) -> Self {
        self.0
            .mut_unknown_fields()
            .add_length_delimited(field, value);
        self
    }

    #[must_use]
    pub fn with_message(self, field: u32, message: &Fields) -> Self {
        let bytes = message.0.unknown_fields().write_to_bytes();
        self.with_bytes(field, bytes)
    }

    fn values(&self, field: u32) -> impl Iterator<Item = UnknownValueRef<'_>> {
        let fields = self.0.unknown_fields().iter();
        fields.filter_map(move |(number, value)| (number == field).then_some(value))
    }

    /// The last value of a numeric field, 0 if it is not there.
    pub fn number(&self, field: u32) -> u64 {
        self.values(field)
            .filter_map(|value| match value {
                UnknownValueRef::Varint(value) | UnknownValueRef::Fixed64(value) => Some(value),
                UnknownValueRef::Fixed32(value) => Some(value.into()),
                UnknownValueRef::LengthDelimited(_) => None,
            })
            .last()
            .unwrap_or_default()
    }

    pub fn flag(&self, field: u32) -> bool {
        self.number(field) != 0
    }

    pub fn all_bytes(&self, field: u32) -> impl Iterator<Item = &[u8]> {
        self.values(field).filter_map(|value| match value {
            UnknownValueRef::LengthDelimited(bytes) => Some(bytes),
            _ => None,
        })
    }

    pub fn text(&self, field: u32) -> String {
        let last = self.all_bytes(field).last().unwrap_or_default();
        String::from_utf8_lossy(last).into_owned()
    }

    /// The messages in a field. Damaged ones are left out.
    pub fn messages(&self, field: u32) -> impl Iterator<Item = Fields> {
        self.all_bytes(field)
            .filter_map(|bytes| Self::parse(bytes).ok())
    }

    pub fn message(&self, field: u32) -> Fields {
        self.messages(field).last().unwrap_or_default()
    }
}

/// Answers can hold personal data, so they are not printed.
impl fmt::Debug for Fields {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Fields")
    }
}

impl RpcMessage for Fields {
    fn parse(reader: &mut dyn Read) -> protobuf::Result<Self> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes)?;
        Self::parse(&bytes)
    }

    fn write(&self, writer: &mut dyn Write) -> protobuf::Result<()> {
        writer.write_all(&self.0.unknown_fields().write_to_bytes())?;
        Ok(())
    }

    fn encode_size(&self) -> usize {
        self.0.unknown_fields().write_to_bytes().len()
    }
}

/// A request to the method `M`. The answer consists of [`Fields`].
pub struct Call<M> {
    fields: Fields,
    method: PhantomData<M>,
}

impl<M: Method> Call<M> {
    pub fn new(fields: Fields) -> Self {
        Self {
            fields,
            method: PhantomData,
        }
    }
}

impl<M> Default for Call<M> {
    fn default() -> Self {
        Self {
            fields: Fields::default(),
            method: PhantomData,
        }
    }
}

impl<M> Clone for Call<M> {
    fn clone(&self) -> Self {
        Self {
            fields: self.fields.clone(),
            method: PhantomData,
        }
    }
}

impl<M> PartialEq for Call<M> {
    fn eq(&self, other: &Self) -> bool {
        self.fields == other.fields
    }
}

impl<M: Method> fmt::Debug for Call<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Call({})", M::NAME)
    }
}

impl<M: Method> Message for Call<M> {
    const NAME: &'static str = M::NAME;

    fn is_initialized(&self) -> bool {
        true
    }

    fn merge_from(&mut self, input: &mut CodedInputStream<'_>) -> protobuf::Result<()> {
        self.fields.merge(input)
    }

    fn write_to_with_cached_sizes(
        &self,
        output: &mut CodedOutputStream<'_>,
    ) -> protobuf::Result<()> {
        output.write_unknown_fields(self.special_fields().unknown_fields())
    }

    fn compute_size(&self) -> u64 {
        let size = protobuf::rt::unknown_fields_size(self.special_fields().unknown_fields());
        let cached = u32::try_from(size).unwrap_or(u32::MAX);
        self.special_fields().cached_size().set(cached);
        size
    }

    fn special_fields(&self) -> &SpecialFields {
        &self.fields.0
    }

    fn mut_special_fields(&mut self) -> &mut SpecialFields {
        &mut self.fields.0
    }

    fn new() -> Self {
        Self::default()
    }

    fn default_instance() -> &'static Self {
        // Only used by generated code for missing nested messages.
        Box::leak(Box::default())
    }
}

impl<M: Method> steam_vent::ServiceMethodRequest for Call<M> {
    const REQ_NAME: &'static str = M::NAME;
    type Response = Fields;

    fn parse(reader: &mut dyn Read) -> protobuf::Result<Self> {
        <Fields as RpcMessage>::parse(reader).map(Self::new)
    }

    fn write(&self, writer: &mut dyn Write) -> protobuf::Result<()> {
        RpcMessage::write(&self.fields, writer)
    }

    fn encode_size(&self) -> usize {
        RpcMessage::encode_size(&self.fields)
    }
}

/// Defines types that name service methods.
#[macro_export]
macro_rules! methods {
    ($($type:ident = $name:literal;)*) => {$(
        #[derive(Debug)]
        struct $type;

        impl $crate::raw::Method for $type {
            const NAME: &'static str = $name;
        }
    )*};
}

#[cfg(test)]
mod tests {
    use super::*;

    crate::methods! { Test = "Test.Run#1"; }

    #[test]
    fn fields_survive_the_way_to_the_wire() -> protobuf::Result<()> {
        let inner = Fields::default()
            .with_text(1, "inside")
            .with_number(2, 7_u32);
        let call = Call::<Test>::new(
            Fields::default()
                .with_number(1, 300_u32)
                .with_fixed64(2, u64::MAX)
                .with_message(3, &inner)
                .with_message(3, &Fields::default()),
        );
        let bytes = call.write_to_bytes()?;
        assert_eq!(bytes.len() as u64, call.compute_size());
        let read = Fields::parse(&bytes)?;
        assert_eq!((read.number(1), read.number(2)), (300, u64::MAX));
        let messages: Vec<_> = read.messages(3).collect();
        assert_eq!(messages.len(), 2);
        assert_eq!(
            (messages[0].text(1).as_str(), messages[0].number(2)),
            ("inside", 7)
        );
        assert_eq!((read.number(9), read.text(9)), (0, String::new()));
        assert!(Fields::parse(&[0x0a, 0x7f]).is_err(), "cut off");
        assert_eq!(format!("{call:?}{read:?}"), "Call(Test.Run#1)Fields");
        Ok(())
    }
}
