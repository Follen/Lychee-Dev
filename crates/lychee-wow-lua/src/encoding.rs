//! Raw source bytes and their corresponding parser input.
use std::sync::OnceLock;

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
    source: Source,
    bom: usize,
    line_starts: OnceLock<Vec<usize>>,
}

#[derive(Debug, Clone)]
enum Source {
    Utf8(String),
    Repaired {
        bytes: Vec<u8>,
        text: String,
        replacements: Vec<Replacement>,
    },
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
        let source = match String::from_utf8(bytes) {
            Ok(text) => Source::Utf8(text),
            Err(error) => {
                let bytes = error.into_bytes();
                let mut replacements = Vec::new();
                let mut text = String::with_capacity(bytes.len() - bom);
                let mut consumed = bom;
                for chunk in bytes[bom..].utf8_chunks() {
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
                Source::Repaired {
                    bytes,
                    text,
                    replacements,
                }
            }
        };
        Self {
            source,
            bom,
            line_starts: OnceLock::new(),
        }
    }

    fn line_starts(&self) -> &[usize] {
        self.line_starts.get_or_init(|| {
            let raw = self.text().as_bytes();
            std::iter::once(0)
                .chain(raw.iter().enumerate().filter_map(|(i, byte)| {
                    (*byte == b'\n' || (*byte == b'\r' && raw.get(i + 1) != Some(&b'\n')))
                        .then_some(i + 1)
                }))
                .collect()
        })
    }

    /// Original bytes including any BOM or malformed UTF-8.
    pub fn raw(&self) -> &[u8] {
        match &self.source {
            Source::Utf8(s) => s.as_bytes(),
            Source::Repaired { bytes, .. } => bytes,
        }
    }

    /// Original bytes, consuming this document.
    pub fn into_raw(self) -> Vec<u8> {
        match self.source {
            Source::Utf8(s) => s.into_bytes(),
            Source::Repaired { bytes, .. } => bytes,
        }
    }

    /// BLAKE3 digest of the original bytes.
    pub fn hash(&self) -> String {
        blake3::hash(self.raw()).to_hex().to_string()
    }

    /// Parser text with the BOM removed and malformed sequences replaced.
    pub fn text(&self) -> &str {
        match &self.source {
            Source::Utf8(s) => &s[self.bom..],
            Source::Repaired { text, .. } => text,
        }
    }

    /// Translate any byte offset in parser input back to the original byte stream.
    pub fn raw_offset(&self, text_offset: usize) -> usize {
        let offset = text_offset.min(self.text().len());
        let Source::Repaired { replacements, .. } = &self.source else {
            return self.bom + offset;
        };
        let prior = replacements.partition_point(|entry| entry.text_start <= offset);
        let Some(entry) = prior.checked_sub(1).and_then(|i| replacements.get(i)) else {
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
        self.line_starts()
            .partition_point(|offset| *offset <= text_offset)
    }

    /// Byte start of a one-based line.
    pub fn line_start(&self, line: usize) -> Option<usize> {
        self.line_starts().get(line.checked_sub(1)?).copied()
    }

    /// Logical lines without CRLF, CR, or LF terminators.
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.line_starts().iter().enumerate().map(|(i, &start)| {
            let end = self
                .line_starts()
                .get(i + 1)
                .copied()
                .unwrap_or_else(|| self.text().len());
            self.text()[start..end].trim_end_matches(['\r', '\n'])
        })
    }

    /// Retrieve the first encoding warning while leaving the text usable.
    pub fn warning(&self) -> Option<EncodingWarning> {
        let Source::Repaired { replacements, .. } = &self.source else {
            return None;
        };
        replacements.first().map(|entry| EncodingWarning {
            line: self.line(entry.text_start),
            zero_based_byte_offset: entry.raw_start,
        })
    }
}
