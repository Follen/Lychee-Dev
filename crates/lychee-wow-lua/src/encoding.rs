//! Raw source bytes and their corresponding parser input.
use std::str;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Location of the first malformed sequence in the original file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EncodingWarning {
    pub line: usize,
    pub zero_based_byte_offset: usize,
}

/// An owned document retaining byte identity through lossy UTF-8 decoding.
#[derive(Debug, Clone)]
pub struct Document {
    bytes: Vec<u8>,
    bom: usize,
    text: String,
    replacements: Vec<Replacement>,
    line_starts: Vec<usize>,
}

#[derive(Debug, Clone)]
struct Replacement {
    text_start: usize,
    raw_start: usize,
    raw_end: usize,
}

impl Document {
    /// Prepare parser text and record malformed byte spans.
    pub fn new(bytes: Vec<u8>) -> Self {
        let bom = if bytes.starts_with(b"\xef\xbb\xbf") {
            3
        } else {
            0
        };
        let mut replacements = Vec::new();
        let data = &bytes[bom..];
        let text = if let Ok(valid) = str::from_utf8(data) {
            valid.to_owned()
        } else {
            let mut text = String::with_capacity(data.len());
            let mut consumed = bom;
            for chunk in data.utf8_chunks() {
                text.push_str(chunk.valid());
                consumed += chunk.valid().len();
                if !chunk.invalid().is_empty() {
                    replacements.push(Replacement {
                        text_start: text.len(),
                        raw_start: consumed,
                        raw_end: consumed + chunk.invalid().len(),
                    });
                    consumed += chunk.invalid().len();
                    text.push('\u{fffd}');
                }
            }
            text
        };
        let raw = text.as_bytes();
        let line_starts = std::iter::once(0)
            .chain(raw.iter().enumerate().filter_map(|(i, byte)| {
                (*byte == b'\n' || (*byte == b'\r' && raw.get(i + 1) != Some(&b'\n')))
                    .then_some(i + 1)
            }))
            .collect();
        Self {
            bytes,
            bom,
            text,
            replacements,
            line_starts,
        }
    }

    /// Original bytes including any BOM or malformed UTF-8.
    pub fn raw(&self) -> &[u8] {
        &self.bytes
    }

    /// Original bytes, consuming this document.
    pub fn into_raw(self) -> Vec<u8> {
        self.bytes
    }

    /// BLAKE3 digest of the original bytes.
    pub fn hash(&self) -> String {
        blake3::hash(&self.bytes).to_hex().to_string()
    }

    /// Parser text with the BOM removed and malformed sequences replaced.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Translate any byte offset in parser input back to the original byte stream.
    pub fn raw_offset(&self, text_offset: usize) -> usize {
        let offset = text_offset.min(self.text().len());
        let prior = self
            .replacements
            .partition_point(|entry| entry.text_start <= offset);
        let Some(entry) = prior.checked_sub(1).and_then(|i| self.replacements.get(i)) else {
            return self.bom + offset;
        };
        let delta = offset - entry.text_start;
        if delta < '\u{fffd}'.len_utf8() {
            entry.raw_start
        } else {
            entry.raw_end + delta - '\u{fffd}'.len_utf8()
        }
    }

    /// One-based line for a byte offset in parser text.
    pub fn line(&self, text_offset: usize) -> usize {
        self.line_starts
            .partition_point(|offset| *offset <= text_offset)
    }

    /// Byte start of a one-based line.
    pub fn line_start(&self, line: usize) -> Option<usize> {
        self.line_starts.get(line.checked_sub(1)?).copied()
    }

    /// Logical lines without CRLF, CR, or LF terminators.
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.line_starts.iter().enumerate().map(|(i, &start)| {
            let end = self
                .line_starts
                .get(i + 1)
                .copied()
                .unwrap_or_else(|| self.text().len());
            self.text()[start..end].trim_end_matches(['\r', '\n'])
        })
    }

    /// Retrieve the first encoding warning while leaving the text usable.
    pub fn warning(&self) -> Option<EncodingWarning> {
        self.replacements.first().map(|entry| EncodingWarning {
            line: self.line(entry.text_start),
            zero_based_byte_offset: entry.raw_start,
        })
    }
}
