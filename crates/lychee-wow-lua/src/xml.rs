//! WoW XML dependencies, frame declarations and Lua handlers.
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{encoding::Document, toc::Load};

/// A named, keyed or inherited XML object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Frame {
    pub tag: String,
    pub name: Option<String>,
    pub parent: Option<String>,
    pub parent_key: Option<String>,
    pub inherits: Vec<String>,
    pub mixins: Vec<String>,
    pub virtual_template: bool,
    /// This widget belongs to a template but does not declare a template of its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub template_child: bool,
    #[serde(default)]
    pub protected: bool,
    pub line: usize,
    /// Line of the closing tag; equal to `line` for empty or unclosed elements.
    #[serde(default)]
    pub end_line: usize,
}

/// Reference to a Lua callback from an XML attribute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Handler {
    pub owner: Option<String>,
    pub tag: String,
    pub target: String,
    pub method: bool,
    pub line: usize,
}

/// Inline handler text and positions in the owning XML document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InlineScript {
    pub owner: Option<String>,
    pub tag: String,
    pub code: String,
    pub line: usize,
    pub line_map: Vec<usize>,
}

/// Tie-break includes and handlers that share a physical line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum XmlStep {
    Load(usize),
    Inline(usize),
}

/// Parsed XML facts, with evidence retained up to any syntax error.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct XmlDocument {
    pub loads: Vec<Load>,
    pub frames: Vec<Frame>,
    pub handlers: Vec<Handler>,
    pub scripts: Vec<InlineScript>,
    pub order: Vec<XmlStep>,
    pub errors: Vec<XmlError>,
}

/// Malformed markup or unsupported entity at an original source line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct XmlError {
    pub line: usize,
    pub message: String,
}

struct Element {
    in_virtual: bool,
    tag: String,
    owner: Option<String>,
    script: Option<InlineScript>,
    frame: Option<usize>,
}

/// Walk XML without resolving external entities or accessing the filesystem.
pub fn parse_xml(document: &Document) -> XmlDocument {
    let mut reader = Reader::from_str(document.text());
    let mut result = XmlDocument::default();
    let mut stack: Vec<Element> = Vec::new();
    let mut root_seen = false;
    let mut declaration_seen = false;
    loop {
        let offset = reader.buffer_position() as usize;
        let line = document.line(offset);
        match reader.read_event() {
            Ok(Event::Start(_) | Event::Empty(_)) if stack.is_empty() && root_seen => {
                result.errors.push(XmlError {
                    line,
                    message: "multiple root elements".into(),
                });
                break;
            }
            Ok(Event::Start(tag)) => {
                root_seen = true;
                let node = element(&tag, stack.last(), line, &mut result);
                stack.push(node);
            }
            Ok(Event::Empty(tag)) => {
                root_seen = true;
                element(&tag, stack.last(), line, &mut result);
            }
            Ok(Event::Text(text)) => {
                if stack.is_empty()
                    && text
                        .iter()
                        .any(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
                {
                    result.errors.push(XmlError {
                        line,
                        message: "text outside the root element".into(),
                    });
                    break;
                }
                if let Some(script) = stack.last_mut().and_then(|node| node.script.as_mut()) {
                    append_script(
                        script,
                        &String::from_utf8_lossy(text.as_ref()),
                        line,
                        EntityMode::Decode,
                        &mut result.errors,
                    );
                }
            }
            Ok(Event::CData(_)) if stack.is_empty() => {
                result.errors.push(XmlError {
                    line,
                    message: "CDATA outside the root element".into(),
                });
                break;
            }
            Ok(Event::CData(text)) => {
                if let Some(script) = stack.last_mut().and_then(|node| node.script.as_mut()) {
                    append_script(
                        script,
                        &String::from_utf8_lossy(text.as_ref()),
                        line,
                        EntityMode::Literal,
                        &mut result.errors,
                    );
                }
            }
            Ok(Event::Comment(_)) => {
                if let Some(script) = stack.last_mut().and_then(|node| node.script.as_mut()) {
                    let newlines = document.line(reader.buffer_position() as usize) - line;
                    append_script(
                        script,
                        &"\n".repeat(newlines),
                        line,
                        EntityMode::Literal,
                        &mut result.errors,
                    );
                }
            }
            Ok(Event::Decl(_) | Event::DocType(_)) if root_seen => {
                result.errors.push(XmlError {
                    line,
                    message: "XML declaration or doctype after the root element begins".into(),
                });
                break;
            }
            Ok(Event::Decl(_)) => {
                if declaration_seen {
                    result.errors.push(XmlError {
                        line,
                        message: "duplicate XML declaration".into(),
                    });
                    break;
                }
                declaration_seen = true;
            }
            Ok(Event::End(_)) => {
                let node = stack.pop();
                if let Some(frame) = node
                    .as_ref()
                    .and_then(|node| node.frame)
                    .and_then(|index| result.frames.get_mut(index))
                {
                    frame.end_line = line;
                }
                if let Some(script) = node.and_then(|node| node.script)
                    && !script.code.trim().is_empty()
                {
                    result.order.push(XmlStep::Inline(result.scripts.len()));
                    result.scripts.push(script);
                }
            }
            Ok(Event::Eof) => {
                if let Some(item) = stack.last() {
                    result.errors.push(XmlError {
                        line,
                        message: format!("unclosed element {}", item.tag),
                    });
                } else if !root_seen {
                    result.errors.push(XmlError {
                        line,
                        message: "missing root element".into(),
                    });
                }
                break;
            }
            Err(error) => {
                result.errors.push(XmlError {
                    line: document.line(reader.error_position() as usize),
                    message: error.to_string(),
                });
                break;
            }
            _ => {}
        }
    }
    result
}

fn element(
    tag: &BytesStart<'_>,
    parent_node: Option<&Element>,
    line: usize,
    result: &mut XmlDocument,
) -> Element {
    let parent = parent_node.and_then(|node| node.owner.as_deref());
    let tag_name = String::from_utf8_lossy(tag.local_name().as_ref()).into_owned();
    let mut attrs = std::collections::BTreeMap::new();
    for attr in tag.attributes() {
        match attr {
            Ok(attr) => match attr.unescape_value() {
                Ok(value) => {
                    attrs.insert(
                        String::from_utf8_lossy(attr.key.local_name().as_ref())
                            .to_ascii_lowercase(),
                        value.into_owned(),
                    );
                }
                Err(error) => result.errors.push(XmlError {
                    line,
                    message: error.to_string(),
                }),
            },
            Err(error) => result.errors.push(XmlError {
                line,
                message: error.to_string(),
            }),
        }
    }
    if (tag_name.eq_ignore_ascii_case("script") || tag_name.eq_ignore_ascii_case("include"))
        && let Some(file) = attrs.get("file")
    {
        result.order.push(XmlStep::Load(result.loads.len()));
        result.loads.push(Load {
            path: file.clone(),
            line,
        });
    }
    let name = attrs.get("name").map(|name| match parent {
        Some(parent) => name.replace("$parent", parent),
        None => name.clone(),
    });
    let parent_key = attrs.get("parentkey").cloned();
    let owner = name
        .clone()
        .or_else(|| match (parent, parent_key.as_deref()) {
            (Some(parent), Some(key)) => Some(format!("{parent}.{key}")),
            (parent, _) => parent.map(str::to_owned),
        });
    let inherits = list_attr(attrs.get("inherits"));
    let mixins = list_attr(attrs.get("mixin"));
    let flag = |key| {
        attrs
            .get(key)
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    };
    let in_virtual = flag("virtual") || parent_node.is_some_and(|node| node.in_virtual);
    let mut frame = None;
    if name.is_some() || parent_key.is_some() || !inherits.is_empty() || !mixins.is_empty() {
        frame = Some(result.frames.len());
        result.frames.push(Frame {
            name,
            inherits,
            mixins,
            parent: parent.map(str::to_owned),
            parent_key,
            virtual_template: in_virtual && !matches!(tag_name.as_str(), "Font" | "FontFamily"),
            template_child: in_virtual
                && !flag("virtual")
                && !matches!(tag_name.as_str(), "Font" | "FontFamily"),
            protected: flag("protected"),
            line,
            end_line: line,
            tag: tag_name.clone(),
        });
    }
    for key in ["function", "method"] {
        if let Some(target) = attrs.get(key) {
            result.handlers.push(Handler {
                owner: owner.clone(),
                tag: tag_name.clone(),
                target: target.clone(),
                method: key == "method",
                line,
            });
        }
    }
    let script = ((tag_name.eq_ignore_ascii_case("Script") && !attrs.contains_key("file"))
        || tag_name.len() > 2
            && tag_name
                .get(..2)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("on")))
    .then(|| InlineScript {
        tag: tag_name.clone(),
        owner: owner.clone(),
        code: String::new(),
        line,
        line_map: Vec::new(),
    });
    Element {
        in_virtual,
        tag: tag_name,
        owner,
        script,
        frame,
    }
}

fn list_attr(value: Option<&String>) -> Vec<String> {
    value
        .into_iter()
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

enum EntityMode {
    Decode,
    Literal,
}

fn append_script(
    script: &mut InlineScript,
    text: &str,
    line: usize,
    mode: EntityMode,
    errors: &mut Vec<XmlError>,
) {
    if script.line_map.is_empty() {
        script.line = line;
        script.line_map.push(line);
    }
    let mut original = line;
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut previous_cr = script.code.ends_with('\r');
    for part in normalized.split_inclusive('\n') {
        if script.code.ends_with('\n')
            && let Some(current) = script.line_map.last_mut()
        {
            *current = original;
        }
        let source = part.strip_suffix('\n').unwrap_or(part);
        let decoded = match mode {
            EntityMode::Decode => match quick_xml::escape::unescape(source) {
                Ok(decoded) => decoded,
                Err(error) => {
                    errors.push(XmlError {
                        line: original,
                        message: error.to_string(),
                    });
                    source.into()
                }
            },
            EntityMode::Literal => source.into(),
        };
        for byte in decoded.bytes() {
            if byte == b'\r' || (byte == b'\n' && !previous_cr) {
                script.line_map.push(original);
            }
            previous_cr = byte == b'\r';
        }
        script.code.push_str(&decoded);
        if part.ends_with('\n') {
            original += 1;
            script.code.push('\n');
            if previous_cr {
                script.line_map.pop();
            }
            script.line_map.push(original);
            previous_cr = false;
        }
    }
}
