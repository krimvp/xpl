//! Port of `packages/indexer/src/scip/proto.ts`.
//!
//! A minimal protobuf wire-format reader and a decoder for the SCIP messages the importer needs
//! (no generated code, no dependency).
//!
//! The field numbers below were checked against `scip.proto` (github.com/scip-code/scip, v0.10.0; the same
//! numbers are used by the indexers we run: scip-typescript 0.4.0, scip-python 0.6.6, scip-go 0.2.7):
//!
//!   Index              metadata=1  documents=2  external_symbols=3
//!   Metadata           tool_info=2 {name=1 version=2}  project_root=3  text_document_encoding=4
//!   Document           relative_path=1  occurrences=2  symbols=3  language=4  position_encoding=6
//!   Occurrence         range=1 (packed int32)  symbol=2  symbol_roles=3  enclosing_range=7
//!                      (newer schema versions add typed_range=8/9 and typed_enclosing_range=10/11)
//!   SymbolInformation  symbol=1  relationships=4  kind=5  display_name=6  enclosing_symbol=8
//!   Relationship       symbol=1  is_reference=2  is_implementation=3  is_type_definition=4  is_definition=5
//!
//! Everything else (documentation, diagnostics, syntax kinds, signatures, ...) is skipped
//! by wire type, as are fields we do not know, so the decoder keeps working when the schema grows.
//! Ranges stay in the SCIP encoding: 0-based `[line, startChar, endChar]` or
//! `[startLine, startChar, endLine, endChar]`, end exclusive, characters in the document's position encoding.
//!
//! Rust: a varint is read into an `f64` with the additions and multiplications of the TypeScript, because
//! that is what a JavaScript number is: a length above 2^53 is the same rounded value on both sides, and the
//! message that prints it prints the same digits. `int32` values are `i64` like every whole number of the
//! port (PORTING.md), after the same 32-bit wrap.

use std::fmt;

use serde::{Deserialize, Serialize};
use xpl_core::util::js_number_to_string;

use crate::files::read_utf8;

/// Thrown for input that is not valid protobuf (truncated buffers, bad wire types, ...).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtoError {
    pub message: String,
}

impl ProtoError {
    pub fn new(message: impl Into<String>, offset: Option<usize>) -> ProtoError {
        let message = message.into();
        ProtoError {
            message: match offset {
                None => message,
                Some(offset) => format!("{message} (at byte {offset})"),
            },
        }
    }
}

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProtoError {}

impl From<ProtoError> for xpl_core::Error {
    fn from(error: ProtoError) -> xpl_core::Error {
        xpl_core::Error::new(error.message)
    }
}

/// Protobuf wire types.
#[allow(non_snake_case, non_upper_case_globals)]
pub mod WireType {
    pub const Varint: i64 = 0;
    pub const Fixed64: i64 = 1;
    pub const Bytes: i64 = 2;
    pub const StartGroup: i64 = 3;
    pub const EndGroup: i64 = 4;
    pub const Fixed32: i64 = 5;
}

// Protobuf strings are content: a leading BOM is part of embedded source and its snapshot hash.
fn utf8(bytes: &[u8]) -> String {
    read_utf8(bytes)
}

/// Deepest group nesting `skip` follows before giving up (groups are deprecated; this only guards recursion).
const MAX_GROUP_DEPTH: usize = 64;

/// Field number and wire type of a field. A field number above `u64::MAX` (a ten-byte tag) is `u64::MAX`:
/// no caller compares it with anything but a small number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tag {
    pub field: u64,
    pub wire_type: i64,
}

/// A cursor over a byte range of a protobuf message.
#[derive(Clone, Debug)]
pub struct ProtoReader<'a> {
    pub buf: &'a [u8],
    pub pos: usize,
    pub end: usize,
}

impl<'a> ProtoReader<'a> {
    /// A reader over the whole buffer.
    pub fn new(buf: &'a [u8]) -> ProtoReader<'a> {
        ProtoReader {
            buf,
            pos: 0,
            end: buf.len(),
        }
    }

    /// A reader over `start..end` of the buffer.
    pub fn range(buf: &'a [u8], start: i64, end: i64) -> Result<ProtoReader<'a>, ProtoError> {
        if start < 0 || end > buf.len() as i64 || start > end {
            return Err(ProtoError::new(
                format!(
                    "invalid reader range {start}..{end} for a {} byte buffer",
                    buf.len()
                ),
                None,
            ));
        }
        Ok(ProtoReader {
            buf,
            pos: start as usize,
            end: end as usize,
        })
    }

    /// True once every byte has been consumed.
    pub fn done(&self) -> bool {
        self.pos >= self.end
    }

    /// An unsigned base-128 varint as a number. Exact up to 2^53 - 1 (SCIP never needs more); the bits of
    /// wider values are approximated. Use `read_int32` for `int32`/`enum` fields, which may be sign-extended.
    pub fn read_varint(&mut self) -> Result<f64, ProtoError> {
        let mut result = 0.0_f64;
        let mut scale = 1.0_f64;
        for _ in 0..10 {
            if self.pos >= self.end {
                return Err(ProtoError::new("truncated varint", Some(self.pos)));
            }
            let byte = self.buf[self.pos];
            self.pos += 1;
            result += f64::from(byte & 0x7f) * scale;
            if byte & 0x80 == 0 {
                return Ok(result);
            }
            scale *= 128.0;
        }
        Err(ProtoError::new(
            "varint longer than 10 bytes",
            Some(self.pos),
        ))
    }

    /// A varint read as a signed 32-bit integer: negative values arrive as 10-byte sign-extended varints.
    pub fn read_int32(&mut self) -> Result<i64, ProtoError> {
        let mut low: u32 = 0;
        let mut shift: u32 = 0;
        for _ in 0..10 {
            if self.pos >= self.end {
                return Err(ProtoError::new("truncated varint", Some(self.pos)));
            }
            let byte = self.buf[self.pos];
            self.pos += 1;
            if shift < 32 {
                low |= u32::from(byte & 0x7f) << shift;
            }
            if byte & 0x80 == 0 {
                return Ok(i64::from(low as i32));
            }
            shift += 7;
        }
        Err(ProtoError::new(
            "varint longer than 10 bytes",
            Some(self.pos),
        ))
    }

    /// Field number and wire type of the next field.
    pub fn read_tag(&mut self) -> Result<Tag, ProtoError> {
        let at = self.pos;
        let tag = self.read_varint()?;
        let field = (tag / 8.0).floor();
        if field < 1.0 {
            return Err(ProtoError::new(
                format!("invalid field number {}", js_number_to_string(field)),
                Some(at),
            ));
        }
        Ok(Tag {
            // `as` saturates.
            field: field as u64,
            wire_type: (tag % 8.0) as i64,
        })
    }

    /// The payload of a length-delimited field, as a view (no copy).
    pub fn read_bytes(&mut self) -> Result<&'a [u8], ProtoError> {
        let length = self.read_varint()?;
        if length > (self.end - self.pos) as f64 {
            return Err(ProtoError::new(
                format!(
                    "length-delimited field of {} bytes overruns its message",
                    js_number_to_string(length)
                ),
                Some(self.pos),
            ));
        }
        let length = length as usize;
        let bytes = &self.buf[self.pos..self.pos + length];
        self.pos += length;
        Ok(bytes)
    }

    /// A length-delimited UTF-8 string.
    pub fn read_string(&mut self) -> Result<String, ProtoError> {
        Ok(utf8(self.read_bytes()?))
    }

    /// A reader over the payload of the next length-delimited field (a nested message).
    pub fn read_message(&mut self) -> Result<ProtoReader<'a>, ProtoError> {
        let length = self.read_varint()?;
        if length > (self.end - self.pos) as f64 {
            return Err(ProtoError::new(
                format!(
                    "nested message of {} bytes overruns its parent",
                    js_number_to_string(length)
                ),
                Some(self.pos),
            ));
        }
        let length = length as usize;
        let reader = ProtoReader {
            buf: self.buf,
            pos: self.pos,
            end: self.pos + length,
        };
        self.pos += length;
        Ok(reader)
    }

    /// Append the values of a `repeated int32` field to `into`. Handles both encodings a parser must accept:
    /// packed (`wire_type` 2: one length-delimited blob of varints) and unpacked (`wire_type` 0: one value).
    pub fn read_repeated_int32(
        &mut self,
        wire_type: i64,
        into: &mut Vec<i64>,
    ) -> Result<(), ProtoError> {
        if wire_type == WireType::Varint {
            into.push(self.read_int32()?);
        } else if wire_type == WireType::Bytes {
            let mut packed = self.read_message()?;
            while !packed.done() {
                into.push(packed.read_int32()?);
            }
        } else {
            return Err(ProtoError::new(
                format!("repeated int32 field has wire type {wire_type}"),
                Some(self.pos),
            ));
        }
        Ok(())
    }

    /// Skip the value of a field with this wire type (unknown fields, fields we do not need).
    pub fn skip(&mut self, wire_type: i64) -> Result<(), ProtoError> {
        self.skip_at(wire_type, 0)
    }

    fn skip_at(&mut self, wire_type: i64, depth: usize) -> Result<(), ProtoError> {
        match wire_type {
            WireType::Varint => {
                self.read_varint()?;
                Ok(())
            }
            WireType::Fixed64 => self.advance(8.0),
            WireType::Bytes => {
                let count = self.read_varint()?;
                self.advance(count)
            }
            WireType::Fixed32 => self.advance(4.0),
            WireType::StartGroup => {
                if depth >= MAX_GROUP_DEPTH {
                    return Err(ProtoError::new("groups nested too deeply", Some(self.pos)));
                }
                loop {
                    if self.done() {
                        return Err(ProtoError::new("unterminated group", Some(self.pos)));
                    }
                    let inner = self.read_tag()?.wire_type;
                    if inner == WireType::EndGroup {
                        return Ok(());
                    }
                    self.skip_at(inner, depth + 1)?;
                }
            }
            _ => Err(ProtoError::new(
                format!("unsupported wire type {wire_type}"),
                Some(self.pos),
            )),
        }
    }

    fn advance(&mut self, count: f64) -> Result<(), ProtoError> {
        if count > (self.end - self.pos) as f64 {
            return Err(ProtoError::new("truncated field", Some(self.pos)));
        }
        self.pos += count as usize;
        Ok(())
    }
}

// ─── SCIP messages ────────────────────────────────────────────────────────────────────────────────

/// `scip.SymbolRole` bit flags of `Occurrence.symbol_roles`.
#[allow(non_snake_case, non_upper_case_globals)]
pub mod SymbolRole {
    pub const Definition: i64 = 0x1;
    pub const Import: i64 = 0x2;
    pub const WriteAccess: i64 = 0x4;
    pub const ReadAccess: i64 = 0x8;
    pub const Generated: i64 = 0x10;
    pub const Test: i64 = 0x20;
    pub const ForwardDefinition: i64 = 0x40;
}

/// `scip.PositionEncoding`: how `character` offsets in a document's ranges count.
#[allow(non_snake_case, non_upper_case_globals)]
pub mod PositionEncoding {
    pub const Unspecified: i64 = 0;
    /// UTF-8 code units, i.e. bytes.
    pub const Utf8: i64 = 1;
    /// UTF-16 code units.
    pub const Utf16: i64 = 2;
    /// UTF-32 code units, i.e. code points.
    pub const Utf32: i64 = 3;
}

/// A few `scip.SymbolInformation.Kind` values the importer looks at.
#[allow(non_snake_case, non_upper_case_globals)]
pub mod SymbolKind {
    pub const Unspecified: i64 = 0;
    pub const Class: i64 = 7;
    pub const Enum: i64 = 11;
    pub const Interface: i64 = 21;
    pub const Module: i64 = 29;
    pub const Namespace: i64 = 30;
    pub const Package: i64 = 35;
    pub const Protocol: i64 = 42;
    pub const Struct: i64 = 49;
    pub const Trait: i64 = 53;
    pub const Type: i64 = 54;
    pub const TypeAlias: i64 = 55;
    pub const Union: i64 = 59;
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScipRelationship {
    pub symbol: String,
    pub is_reference: bool,
    pub is_implementation: bool,
    pub is_type_definition: bool,
    pub is_definition: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScipSymbolInformation {
    pub symbol: String,
    pub relationships: Vec<ScipRelationship>,
    /// `SymbolInformation.Kind` (0 = unspecified).
    pub kind: i64,
    pub display_name: String,
    pub enclosing_symbol: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScipOccurrence {
    /// `[line, startChar, endChar]` or `[startLine, startChar, endLine, endChar]`; see the file comment.
    pub range: Vec<i64>,
    /// The empty string when the occurrence carries no symbol (highlighting only).
    pub symbol: String,
    /// Bitset of `SymbolRole`.
    pub symbol_roles: i64,
    /// Same encoding as `range`; empty when absent.
    pub enclosing_range: Vec<i64>,
}

/// Rust: the fields are in the order JavaScript gives the keys (`text` is set last, when the field is there).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScipDocument {
    /// Path relative to the index's project root, `/`-separated.
    pub relative_path: String,
    /// The SCIP language name (`TypeScript`, `Python`, `Go`, ...).
    pub language: String,
    /// `PositionEncoding` of the ranges (0 = unspecified).
    pub position_encoding: i64,
    pub occurrences: Vec<ScipOccurrence>,
    pub symbols: Vec<ScipSymbolInformation>,
    /// Optional source evidence embedded by the producer (Document.text = 5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScipMetadata {
    pub tool_name: String,
    pub tool_version: String,
    pub project_root: String,
    /// `TextEncoding` of the source files on disk (0 = unspecified, 1 = UTF-8, 2 = UTF-16).
    pub text_document_encoding: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScipIndex {
    pub metadata: ScipMetadata,
    pub documents: Vec<ScipDocument>,
    pub external_symbols: Vec<ScipSymbolInformation>,
}

fn decode_relationship(mut reader: ProtoReader) -> Result<ScipRelationship, ProtoError> {
    let mut rel = ScipRelationship::default();
    while !reader.done() {
        let Tag { field, wire_type } = reader.read_tag()?;
        if field == 1 && wire_type == WireType::Bytes {
            rel.symbol = reader.read_string()?;
        } else if field == 2 && wire_type == WireType::Varint {
            rel.is_reference = reader.read_varint()? != 0.0;
        } else if field == 3 && wire_type == WireType::Varint {
            rel.is_implementation = reader.read_varint()? != 0.0;
        } else if field == 4 && wire_type == WireType::Varint {
            rel.is_type_definition = reader.read_varint()? != 0.0;
        } else if field == 5 && wire_type == WireType::Varint {
            rel.is_definition = reader.read_varint()? != 0.0;
        } else {
            reader.skip(wire_type)?;
        }
    }
    Ok(rel)
}

fn decode_symbol_information(mut reader: ProtoReader) -> Result<ScipSymbolInformation, ProtoError> {
    let mut info = ScipSymbolInformation::default();
    while !reader.done() {
        let Tag { field, wire_type } = reader.read_tag()?;
        if field == 1 && wire_type == WireType::Bytes {
            info.symbol = reader.read_string()?;
        } else if field == 4 && wire_type == WireType::Bytes {
            info.relationships
                .push(decode_relationship(reader.read_message()?)?);
        } else if field == 5 && wire_type == WireType::Varint {
            info.kind = reader.read_int32()?;
        } else if field == 6 && wire_type == WireType::Bytes {
            info.display_name = reader.read_string()?;
        } else if field == 8 && wire_type == WireType::Bytes {
            info.enclosing_symbol = reader.read_string()?;
        } else {
            reader.skip(wire_type)?;
        }
    }
    Ok(info)
}

/// `SingleLineRange` (line, start_character, end_character) and `MultiLineRange` (4 numbers), as a flat range.
fn decode_typed_range(mut reader: ProtoReader, multi_line: bool) -> Result<Vec<i64>, ProtoError> {
    let mut values = if multi_line {
        vec![0, 0, 0, 0]
    } else {
        vec![0, 0, 0]
    };
    while !reader.done() {
        let Tag { field, wire_type } = reader.read_tag()?;
        if wire_type == WireType::Varint && field >= 1 && field <= values.len() as u64 {
            values[field as usize - 1] = reader.read_int32()?;
        } else {
            reader.skip(wire_type)?;
        }
    }
    Ok(values)
}

fn decode_occurrence(mut reader: ProtoReader) -> Result<ScipOccurrence, ProtoError> {
    let mut occ = ScipOccurrence::default();
    // The typed forms (newer schemas) win over the deprecated repeated int32 forms.
    let mut typed_range: Option<Vec<i64>> = None;
    let mut typed_enclosing: Option<Vec<i64>> = None;
    while !reader.done() {
        let Tag { field, wire_type } = reader.read_tag()?;
        if field == 1 {
            reader.read_repeated_int32(wire_type, &mut occ.range)?;
        } else if field == 2 && wire_type == WireType::Bytes {
            occ.symbol = reader.read_string()?;
        } else if field == 3 && wire_type == WireType::Varint {
            occ.symbol_roles = reader.read_int32()?;
        } else if field == 7 {
            reader.read_repeated_int32(wire_type, &mut occ.enclosing_range)?;
        } else if (field == 8 || field == 9) && wire_type == WireType::Bytes {
            typed_range = Some(decode_typed_range(reader.read_message()?, field == 9)?);
        } else if (field == 10 || field == 11) && wire_type == WireType::Bytes {
            typed_enclosing = Some(decode_typed_range(reader.read_message()?, field == 11)?);
        } else {
            reader.skip(wire_type)?;
        }
    }
    if let Some(range) = typed_range {
        occ.range = range;
    }
    if let Some(range) = typed_enclosing {
        occ.enclosing_range = range;
    }
    Ok(occ)
}

fn decode_document(mut reader: ProtoReader) -> Result<ScipDocument, ProtoError> {
    let mut doc = ScipDocument::default();
    while !reader.done() {
        let Tag { field, wire_type } = reader.read_tag()?;
        if field == 1 && wire_type == WireType::Bytes {
            doc.relative_path = reader.read_string()?;
        } else if field == 2 && wire_type == WireType::Bytes {
            doc.occurrences
                .push(decode_occurrence(reader.read_message()?)?);
        } else if field == 3 && wire_type == WireType::Bytes {
            doc.symbols
                .push(decode_symbol_information(reader.read_message()?)?);
        } else if field == 4 && wire_type == WireType::Bytes {
            doc.language = reader.read_string()?;
        } else if field == 5 && wire_type == WireType::Bytes {
            doc.text = Some(reader.read_string()?);
        } else if field == 6 && wire_type == WireType::Varint {
            doc.position_encoding = reader.read_int32()?;
        } else {
            reader.skip(wire_type)?;
        }
    }
    Ok(doc)
}

fn decode_metadata(mut reader: ProtoReader) -> Result<ScipMetadata, ProtoError> {
    let mut meta = ScipMetadata::default();
    while !reader.done() {
        let Tag { field, wire_type } = reader.read_tag()?;
        if field == 2 && wire_type == WireType::Bytes {
            let mut tool = reader.read_message()?;
            while !tool.done() {
                let t = tool.read_tag()?;
                if t.field == 1 && t.wire_type == WireType::Bytes {
                    meta.tool_name = tool.read_string()?;
                } else if t.field == 2 && t.wire_type == WireType::Bytes {
                    meta.tool_version = tool.read_string()?;
                } else {
                    tool.skip(t.wire_type)?;
                }
            }
        } else if field == 3 && wire_type == WireType::Bytes {
            meta.project_root = reader.read_string()?;
        } else if field == 4 && wire_type == WireType::Varint {
            meta.text_document_encoding = reader.read_int32()?;
        } else {
            reader.skip(wire_type)?;
        }
    }
    Ok(meta)
}

/// Decode a serialized `scip.Index` (the contents of an `index.scip` file).
pub fn decode_index(bytes: &[u8]) -> Result<ScipIndex, ProtoError> {
    let mut reader = ProtoReader::new(bytes);
    let mut index = ScipIndex::default();
    while !reader.done() {
        let Tag { field, wire_type } = reader.read_tag()?;
        if field == 1 && wire_type == WireType::Bytes {
            index.metadata = decode_metadata(reader.read_message()?)?;
        } else if field == 2 && wire_type == WireType::Bytes {
            index
                .documents
                .push(decode_document(reader.read_message()?)?);
        } else if field == 3 && wire_type == WireType::Bytes {
            index
                .external_symbols
                .push(decode_symbol_information(reader.read_message()?)?);
        } else {
            reader.skip(wire_type)?;
        }
    }
    Ok(index)
}

/// A SCIP range normalised to four numbers: 0-based, end exclusive, in the document's position encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScipRange {
    pub start_line: i64,
    pub start_char: i64,
    pub end_line: i64,
    pub end_char: i64,
}

/// Normalise a 3- or 4-element SCIP range; `None` for anything else or for an inverted range.
pub fn parse_scip_range(range: &[i64]) -> Option<ScipRange> {
    let r = match *range {
        [line, start, end] => ScipRange {
            start_line: line,
            start_char: start,
            end_line: line,
            end_char: end,
        },
        [start_line, start_char, end_line, end_char] => ScipRange {
            start_line,
            start_char,
            end_line,
            end_char,
        },
        _ => return None,
    };
    if r.start_line < 0 || r.start_char < 0 {
        return None;
    }
    if r.end_line < r.start_line || (r.end_line == r.start_line && r.end_char < r.start_char) {
        return None;
    }
    Some(r)
}
