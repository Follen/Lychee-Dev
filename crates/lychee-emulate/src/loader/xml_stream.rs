// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/loader/xml_file.rs, GPL-3.0-only).
use super::bytecode::{put_entry, seal, take_entry, unseal};
use crate::{BytecodeCachePolicy, lua_api::SimState, xml::XmlElement};
use quick_xml::{
    Reader, Writer,
    events::{BytesEnd, BytesStart, Event},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};
use std::{collections::HashMap, ops::Range};

type Key = [u8; 32];

#[derive(Default, Clone)]
pub struct XmlPack {
    documents: Records<Vec<String>>,
    nodes: Records<ParsedNode>,
    dirty: bool,
}

type Records<T> = Arc<BTreeMap<Key, Arc<Record<T>>>>;

struct Record<T> {
    stored: Option<Arc<[u8]>>,
    parsed: OnceLock<Arc<T>>,
}

impl<T: DeserializeOwned> Record<T> {
    fn get(&self) -> Option<Arc<T>> {
        if let Some(value) = self.parsed.get() {
            return Some(value.clone());
        }
        let value = serde_json::from_slice(self.stored.as_deref()?).ok()?;
        Some(self.parsed.get_or_init(|| Arc::new(value)).clone())
    }
}

fn insert<T>(records: &mut Records<T>, key: Key, value: T) -> Arc<T> {
    let value = Arc::new(value);
    Arc::make_mut(records).insert(
        key,
        Arc::new(Record {
            stored: None,
            parsed: OnceLock::from(value.clone()),
        }),
    );
    value
}

#[derive(Serialize, Deserialize)]
pub(super) struct ParsedNode {
    // An included XML or Lua script may have changed an intrinsic since the previous load.
    aliases: BTreeMap<String, Option<String>>,
    pub element: XmlElement,
}

fn intrinsic<'a>(state: &'a SimState, tag: &str) -> Option<&'a str> {
    state
        .templates
        .get_template(tag)
        .filter(|e| e.frame.intrinsic == Some(true))
        .map(|e| e.widget_type.as_str())
}

fn document(text: &str) -> Result<Vec<String>, String> {
    let normalized = crate::xml::preprocess_xml(text.trim_start_matches('\u{feff}'))
        .map_err(|e| e.to_string())?;
    Ok(elements(&normalized)?
        .into_iter()
        .map(|r| normalized[r].to_owned())
        .collect())
}

pub(super) fn prepared_document(
    text: &str,
    state: &mut SimState,
) -> Result<Arc<Vec<String>>, String> {
    if matches!(state.cache_policy, BytecodeCachePolicy::Disabled) {
        return document(text).map(Arc::new);
    }
    let key = *blake3::hash(text.as_bytes()).as_bytes();
    let pack = &mut state.chunks.xml;
    if let Some(doc) = pack.documents.get(&key).and_then(|r| r.get()) {
        return Ok(doc);
    }
    let doc = document(text)?;
    pack.dirty = true;
    Ok(insert(&mut pack.documents, key, doc))
}

pub(super) fn prepared_node(text: &str, state: &mut SimState) -> Result<Arc<ParsedNode>, String> {
    let enabled = !matches!(state.cache_policy, BytecodeCachePolicy::Disabled);
    let key = *blake3::hash(text.as_bytes()).as_bytes();
    if enabled
        && let Some(node) = state.chunks.xml.nodes.get(&key).and_then(|r| r.get())
        && node
            .aliases
            .iter()
            .all(|(tag, value)| intrinsic(state, tag) == value.as_deref())
    {
        return Ok(node);
    }
    let mut aliases = BTreeMap::new();
    let expanded = expand(text, state, &mut aliases)?;
    let element = quick_xml::de::from_str(&expanded).map_err(|e| e.to_string())?;
    let node = ParsedNode { aliases, element };
    if !enabled {
        return Ok(Arc::new(node));
    }
    let pack = &mut state.chunks.xml;
    pack.dirty = true;
    Ok(insert(&mut pack.nodes, key, node))
}

impl XmlPack {
    pub const ABI: &'static str = "xml-1";

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let mut input = unseal(b"LYXML001", bytes)?;
        let mut pack = Self::default();
        while !input.is_empty() {
            let (&kind, rest) = input.split_first()?;
            input = rest;
            let (key, value) = take_entry(&mut input)?;
            fn add<T>(rows: &mut Records<T>, key: Key, bytes: &[u8]) -> bool {
                Arc::make_mut(rows)
                    .insert(
                        key,
                        Arc::new(Record {
                            stored: Some(Arc::from(bytes)),
                            parsed: OnceLock::new(),
                        }),
                    )
                    .is_none()
            }
            if !match kind {
                0 => add(&mut pack.documents, key, value),
                1 => add(&mut pack.nodes, key, value),
                _ => false,
            } {
                return None;
            }
        }
        Some(pack)
    }

    fn to_bytes(&self) -> Vec<u8> {
        fn append<T: Serialize + DeserializeOwned>(
            out: &mut Vec<u8>,
            kind: u8,
            records: &Records<T>,
        ) {
            for (key, record) in records.iter() {
                let encoded;
                let bytes = if let Some(bytes) = &record.stored {
                    bytes.as_ref()
                } else {
                    let Some(value) = record.parsed.get() else {
                        continue;
                    };
                    let Ok(bytes) = serde_json::to_vec(value.as_ref()) else {
                        continue;
                    };
                    // Preserve special XML floats and custom deserializers exactly.
                    if kind == 1
                        && !serde_json::from_slice::<T>(&bytes)
                            .ok()
                            .and_then(|v| serde_json::to_vec(&v).ok())
                            .is_some_and(|v| v == bytes)
                    {
                        continue;
                    }
                    encoded = bytes;
                    &encoded
                };
                out.push(kind);
                put_entry(out, key, bytes);
            }
        }
        let mut payload = Vec::new();
        append(&mut payload, 0, &self.documents);
        append(&mut payload, 1, &self.nodes);
        seal(b"LYXML001", payload)
    }

    pub(crate) fn save_if_changed(
        &mut self,
        save: impl FnOnce(&[u8]) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        if self.dirty {
            save(&self.to_bytes())?;
            self.dirty = false;
        }
        Ok(())
    }
}

/// Split only at direct children of Ui. Includes and scripts can declare an
/// intrinsic before the next sibling is decoded by the fixed FrameXML schema.
pub(super) fn elements(text: &str) -> Result<Vec<Range<usize>>, String> {
    let mut reader = Reader::from_str(text);
    let mut output = Vec::new();
    let mut roots = 0usize;
    let mut depth = 0usize;
    let mut start = 0;
    loop {
        let offset = reader.buffer_position() as usize;
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(_) => {
                if depth == 0 {
                    roots += 1;
                }
                if depth == 1 {
                    start = offset;
                }
                depth += 1;
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                if depth == 1 {
                    output.push(start..reader.buffer_position() as usize);
                }
            }
            Event::Empty(_) if depth == 0 => roots += 1,
            Event::Text(t) if depth == 0 && !t.iter().all(u8::is_ascii_whitespace) => {
                return Err("unexpected content outside XML root".into());
            }
            Event::Empty(_) if depth == 1 => output.push(offset..reader.buffer_position() as usize),
            Event::Eof => break,
            _ => {}
        }
    }
    if roots != 1 || depth != 0 {
        return Err("expected one closed XML root".into());
    }
    Ok(output)
}

fn expand(
    text: &str,
    state: &SimState,
    aliases: &mut BTreeMap<String, Option<String>>,
) -> Result<String, String> {
    let mut reader = Reader::from_str(text);
    let mut writer = Writer::new(Vec::new());
    let mut locals = HashMap::<String, String>::new();
    let mut closings = Vec::new();
    loop {
        let event = reader.read_event().map_err(|e| e.to_string())?;
        let empty = matches!(event, Event::Empty(_));
        let write = match event {
            Event::Start(tag) | Event::Empty(tag) => {
                let qname = tag.name();
                let name = std::str::from_utf8(qname.as_ref()).map_err(|e| e.to_string())?;
                let base = locals.get(name).cloned().or_else(|| {
                    if let Some(base) = aliases.get(name) {
                        return base.clone();
                    }
                    let base = intrinsic(state, name).map(str::to_owned);
                    aliases.insert(name.to_owned(), base.clone());
                    base
                });
                let value = |key: &str| -> Result<Option<String>, String> {
                    tag.try_get_attribute(key)
                        .map_err(|e| e.to_string())?
                        .map(|a| {
                            a.decode_and_unescape_value(reader.decoder())
                                .map(|s| s.into_owned())
                                .map_err(|e| e.to_string())
                        })
                        .transpose()
                };
                if matches!(value("intrinsic")?.as_deref(), Some("true" | "1"))
                    && let Some(alias) = value("name")?
                {
                    locals.insert(alias, base.clone().unwrap_or_else(|| name.to_owned()));
                }
                let close = base.clone();
                let mapped = if let Some(base) = base {
                    let inherits = value("inherits")?
                        .map_or_else(|| name.to_owned(), |p| format!("{name},{p}"));
                    let mut mapped = BytesStart::new(base);
                    for attr in tag.attributes() {
                        let attr = attr.map_err(|e| e.to_string())?;
                        if attr.key.as_ref() != b"inherits" {
                            mapped.push_attribute(attr);
                        }
                    }
                    mapped.push_attribute(("inherits", inherits.as_str()));
                    mapped
                } else {
                    tag
                };
                if empty {
                    Event::Empty(mapped)
                } else {
                    closings.push(close);
                    Event::Start(mapped)
                }
            }
            Event::End(tag) => Event::End(closings.pop().flatten().map_or(tag, BytesEnd::new)),
            Event::Eof => break,
            other => other,
        };
        writer.write_event(write).map_err(|e| e.to_string())?;
    }
    String::from_utf8(writer.into_inner()).map_err(|e| e.to_string())
}
