// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/loader/xml_file.rs, GPL-3.0-only).
use crate::lua_api::SimState;
use quick_xml::{
    Reader, Writer,
    events::{BytesEnd, BytesStart, Event},
};
use std::{collections::HashMap, ops::Range};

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

pub(super) fn expand(text: &str, state: &SimState) -> Result<String, String> {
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
                    state
                        .templates
                        .get_template(name)
                        .filter(|e| e.frame.intrinsic == Some(true))
                        .map(|e| e.widget_type.clone())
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
