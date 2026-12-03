//! Semantic version diff between two pinned snapshots with optional filters and field-level summaries.
use std::collections::{BTreeMap, BTreeSet};

use lychee_wow_lua::analyzer::Location;

use super::*;

/// Whether a diff entry was added, removed, or modified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Removed,
    Modified,
}

/// Optional filters and pagination for `diff_with`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct DiffOptions {
    pub offset: usize,
    pub limit: Option<usize>,
    /// Case-insensitive substring filter on symbol name.
    pub filter: Option<String>,
    /// Category filter (e.g. "function", "event", "structure", "enumeration", "xml_template", "mixin", "api").
    pub topic: Option<String>,
    /// Filter by added / removed / modified.
    pub change: Option<ChangeKind>,
}

/// One semantic change to a declared API, template or mixin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Change {
    pub category: String,
    pub name: String,
    pub change_kind: ChangeKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_location: Option<Location>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_location: Option<Location>,
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub security_changed: bool,
}

/// Changes and measured coverage for both fixed snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Diff {
    pub before: String,
    pub after: String,
    pub changes: Page<Change>,
    pub before_coverage: Coverage,
}

/// Compare API signatures, security, XML templates and mixin shape across revisions.
///
/// # Errors
/// Rejects invalid pagination or unreadable archived facts.
pub fn diff(
    before: &SnapshotFile,
    after: &SnapshotFile,
    offset: usize,
    limit: Option<usize>,
) -> Result<Diff> {
    diff_with(
        before,
        after,
        &DiffOptions {
            offset,
            limit,
            ..DiffOptions::default()
        },
    )
}

/// Compare two snapshots with optional name, category/topic, and change-kind filters.
///
/// # Errors
/// Rejects invalid pagination or unreadable archived facts.
pub fn diff_with(
    before: &SnapshotFile,
    after: &SnapshotFile,
    options: &DiffOptions,
) -> Result<Diff> {
    let left = semantic_manifest(before)?;
    let right = semantic_manifest(after)?;
    let keys: BTreeSet<_> = left.keys().chain(right.keys()).collect();
    let filter_lower = options
        .filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let topic_lower = options
        .topic
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let mut page = PageBuilder::new(options.offset, options.limit)?;
    for (category, name) in keys {
        if let Some(ref topic) = topic_lower
            && !category_matches_topic(category, topic)
        {
            continue;
        }
        if let Some(ref filter) = filter_lower
            && !name.to_ascii_lowercase().contains(filter)
        {
            continue;
        }
        let key = (category.clone(), name.clone());
        let left_entry = left.get(&key);
        let right_entry = right.get(&key);
        let before_val = left_entry.map(|e| &e.value);
        let after_val = right_entry.map(|e| &e.value);
        if before_val == after_val {
            continue;
        }
        let change_kind = match (before_val, after_val) {
            (None, Some(_)) => ChangeKind::Added,
            (Some(_), None) => ChangeKind::Removed,
            (Some(_), Some(_)) => ChangeKind::Modified,
            (None, None) => continue,
        };
        if options.change.is_some_and(|wanted| wanted != change_kind) {
            continue;
        }
        let security = |value: Option<&Value>| {
            value
                .and_then(|value| value.get("security"))
                .filter(|value| value.as_array().is_some_and(|entries| !entries.is_empty()))
                .cloned()
        };
        let security_changed = security(before_val) != security(after_val);
        let summary = summarize_change(
            category,
            change_kind,
            before_val,
            after_val,
            security_changed,
        );
        if !page.add(Change {
            category: category.clone(),
            name: name.clone(),
            change_kind,
            summary,
            before_location: left_entry.and_then(|e| e.location.clone()),
            after_location: right_entry.and_then(|e| e.location.clone()),
            before: left_entry.map(ManifestEntry::located_value),
            after: right_entry.map(ManifestEntry::located_value),
            security_changed,
        }) {
            break;
        }
    }
    Ok(Diff {
        before: before.commit().into(),
        after: after.commit().into(),
        changes: page.finish(after),
        before_coverage: before.coverage(),
    })
}

fn category_matches_topic(category: &str, topic: &str) -> bool {
    if category.eq_ignore_ascii_case(topic) {
        return true;
    }
    match topic {
        "api" => !matches!(category, "xml_template" | "mixin"),
        "xml" | "template" => category == "xml_template",
        "lua" => category == "mixin",
        _ => false,
    }
}

fn summarize_change(
    category: &str,
    kind: ChangeKind,
    before: Option<&Value>,
    after: Option<&Value>,
    security_changed: bool,
) -> String {
    match kind {
        ChangeKind::Added => {
            if security_changed {
                "added (with security flags)".into()
            } else {
                "added".into()
            }
        }
        ChangeKind::Removed => "removed".into(),
        ChangeKind::Modified => {
            let mut parts = Vec::new();
            match category {
                "xml_template" => {
                    let inherits = |v: Option<&Value>| -> BTreeSet<String> {
                        v.and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .flat_map(|f| {
                                f.get("inherits")
                                    .and_then(Value::as_array)
                                    .into_iter()
                                    .flatten()
                                    .filter_map(|s| s.as_str().map(str::to_owned))
                            })
                            .collect()
                    };
                    if let Some(delta) = diff_sets("inherits", &inherits(before), &inherits(after))
                    {
                        parts.push(delta);
                    }
                    let mixins = |v: Option<&Value>| -> BTreeSet<String> {
                        v.and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .flat_map(|f| {
                                f.get("mixins")
                                    .and_then(Value::as_array)
                                    .into_iter()
                                    .flatten()
                                    .filter_map(|s| s.as_str().map(str::to_owned))
                            })
                            .collect()
                    };
                    if let Some(delta) = diff_sets("mixins", &mixins(before), &mixins(after)) {
                        parts.push(delta);
                    }
                }
                "mixin" => {
                    let set = |v: Option<&Value>| -> BTreeSet<String> {
                        v.and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(|s| s.as_str().map(str::to_owned))
                            .collect()
                    };
                    if let Some(delta) = diff_sets("shape", &set(before), &set(after)) {
                        parts.push(delta);
                    }
                }
                _ => {
                    for section in ["arguments", "returns", "payload", "fields"] {
                        let names = |v: Option<&Value>| -> BTreeSet<String> {
                            v.and_then(|obj| obj.get("declarations"))
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                .flat_map(|decl| {
                                    decl.get(section)
                                        .and_then(Value::as_array)
                                        .into_iter()
                                        .flatten()
                                        .filter_map(|slot| {
                                            let n = slot.get("name")?.as_str()?;
                                            let ty = slot
                                                .get("lua_type")
                                                .and_then(Value::as_str)
                                                .unwrap_or("");
                                            let opt = if slot.get("nilable")
                                                == Some(&Value::Bool(true))
                                            {
                                                "?"
                                            } else {
                                                ""
                                            };
                                            Some(format!("{n}:{ty}{opt}"))
                                        })
                                })
                                .collect()
                        };
                        if let Some(delta) = diff_sets(section, &names(before), &names(after)) {
                            parts.push(delta);
                        }
                    }
                }
            }
            if security_changed {
                parts.push("security changed".into());
            }
            if parts.is_empty() {
                "modified".into()
            } else {
                parts.join("; ")
            }
        }
    }
}

fn diff_sets(label: &str, left: &BTreeSet<String>, right: &BTreeSet<String>) -> Option<String> {
    if left == right {
        return None;
    }
    let added: Vec<String> = right
        .difference(left)
        .take(6)
        .map(|s| format!("+{s}"))
        .collect();
    let removed: Vec<String> = left
        .difference(right)
        .take(6)
        .map(|s| format!("-{s}"))
        .collect();
    let mut items = Vec::new();
    items.extend(added);
    items.extend(removed);
    let extra = (right.difference(left).count().saturating_sub(6))
        + (left.difference(right).count().saturating_sub(6));
    if extra > 0 {
        items.push(format!("(+{extra} more)"));
    }
    Some(format!("{label}: {}", items.join(", ")))
}

struct ManifestEntry {
    value: Value,
    location: Option<Location>,
    declaration_locations: Vec<(String, usize)>,
    template_lines: Vec<(usize, usize)>,
}

impl ManifestEntry {
    fn located_value(&self) -> Value {
        let mut value = self.value.clone();
        if let Some(rows) = value.get_mut("declarations").and_then(Value::as_array_mut) {
            for (row, (path, line)) in rows.iter_mut().zip(&self.declaration_locations) {
                row["line"] = (*line).into();
                row["path"] = path.clone().into();
            }
        }
        if let Some(rows) = value.as_array_mut() {
            for (row, (line, end)) in rows.iter_mut().zip(&self.template_lines) {
                row["line"] = (*line).into();
                row["end_line"] = (*end).into();
            }
        }
        value
    }
}

fn semantic_manifest(index: &SnapshotFile) -> Result<BTreeMap<(String, String), ManifestEntry>> {
    let mut api = BTreeMap::<(String, String), Vec<ApiRecord>>::new();
    for record in index.api()? {
        let category = serde_json::to_value(record.kind)?
            .as_str()
            .unwrap_or("api")
            .to_owned();
        api.entry((category, record.name.clone()))
            .or_default()
            .push(record);
    }
    let mut manifest = BTreeMap::new();
    for (key, entries) in api {
        let mut entries: Vec<_> = entries
            .into_iter()
            .map(|mut entry| {
                let location = (std::mem::take(&mut entry.path), entry.line);
                entry.line = 0;
                entry.documentation.clear();
                for slot in entry
                    .arguments
                    .iter_mut()
                    .chain(&mut entry.returns)
                    .chain(&mut entry.payload)
                    .chain(&mut entry.fields)
                {
                    slot.documentation.clear();
                }
                serde_json::to_value(entry).map(|value| (value, location))
            })
            .collect::<serde_json::Result<_>>()?;
        entries.sort_by_cached_key(|(value, location)| {
            (
                value.to_string(),
                path_penalty(&location.0),
                location.clone(),
            )
        });
        let location = entries
            .iter()
            .map(|(_, loc)| loc)
            .filter(|(path, _)| !path.is_empty())
            .min_by_key(|(path, line)| (path_penalty(path), path, *line))
            .map(|(path, line)| Location {
                path: path.clone(),
                line: *line,
                byte: None,
            });
        entries.dedup_by(|a, b| a.0 == b.0);
        let (entries, declaration_locations): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
        let mut security = Vec::new();
        let has_flags = |flags: &Value| flags.as_object().is_some_and(|map| !map.is_empty());
        for entry in &entries {
            let mut slot_flags = Vec::new();
            for section in ["arguments", "returns", "payload", "fields"] {
                for (index, slot) in entry[section].as_array().into_iter().flatten().enumerate() {
                    if has_flags(&slot["security"]) {
                        slot_flags.push(serde_json::json!({"section": section, "index": index, "security": slot["security"]}));
                    }
                }
            }
            if slot_flags.is_empty() && !has_flags(&entry["security"]) {
                continue;
            }
            let signature: Vec<_> = ["arguments", "returns", "payload", "fields"]
                .iter()
                .map(|section| {
                    entry[section]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|slot| {
                            (
                                &slot["name"],
                                &slot["lua_type"],
                                &slot["inner_type"],
                                &slot["nilable"],
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            security.push(serde_json::json!({"signature":signature,"security":entry["security"],"slots":slot_flags}));
        }
        security.sort_by_key(Value::to_string);
        manifest.insert(
            key,
            ManifestEntry {
                value: serde_json::json!({"declarations": entries, "security": security}),
                template_lines: Vec::new(),
                declaration_locations,
                location,
            },
        );
    }
    let mut templates = BTreeMap::<String, Vec<(Value, Location, usize)>>::new();
    for file in index
        .files()
        .iter()
        .filter(|file| Topic::from(&file.topic) == Topic::Xml)
    {
        let doc = Document::new(file.bytes.as_slice().to_vec());
        let xml = lychee_wow_lua::xml::parse_xml(&doc);
        for mut frame in xml
            .frames
            .into_iter()
            .filter(|frame| frame.virtual_template && !frame.template_child)
        {
            if let Some(name) = frame.name.clone() {
                let loc = Location {
                    path: file.path.as_str().into(),
                    line: frame.line,
                    byte: None,
                };
                let end_line = frame.end_line;
                frame.line = 0;
                frame.end_line = 0;
                templates.entry(name).or_default().push((
                    serde_json::to_value(frame)?,
                    loc,
                    end_line,
                ));
            }
        }
    }
    for (name, mut variants) in templates {
        variants.sort_by_cached_key(|(v, loc, _)| (v.to_string(), loc.clone()));
        variants.dedup_by(|a, b| a.0 == b.0);
        let location = variants.first().map(|(_, loc, _)| loc.clone());
        let (variants, positions): (Vec<_>, Vec<_>) = variants
            .into_iter()
            .map(|(v, loc, end)| (v, (loc.line, end)))
            .unzip();
        manifest.insert(
            ("xml_template".into(), name),
            ManifestEntry {
                value: Value::Array(variants),
                template_lines: positions,
                declaration_locations: Vec::new(),
                location,
            },
        );
    }
    let files = index.files();
    let mut mixins = BTreeMap::<String, (Option<Location>, BTreeSet<String>)>::new();
    for row in index
        .symbols()
        .iter()
        .filter(|row| Topic::from(&row.topic) == Topic::Lua)
    {
        let name = row.name.as_str();
        let (base, member) = name.split_once('.').unwrap_or((name, ""));
        if base.ends_with("Mixin") && row.kind.as_str() != "assignment" {
            let loc = files.get(row.file.to_native() as usize).map(|f| Location {
                path: f.path.as_str().into(),
                line: row.line.to_native() as usize,
                byte: None,
            });
            let entry = mixins
                .entry(base.into())
                .or_insert_with(|| (loc, BTreeSet::new()));
            if !member.is_empty() {
                entry.1.insert(format!("member:{member}"));
            }
        }
    }
    // Only include Lua mixin inheritance edges (exclude XML frames from `mixin` category).
    for row in index.edges().iter().filter(|edge| edge.kind == 3) {
        let is_lua = files
            .get(row.file.to_native() as usize)
            .is_some_and(|f| Topic::from(&f.topic) == Topic::Lua);
        if is_lua && row.from.as_str() != "<file>" {
            let loc = files.get(row.file.to_native() as usize).map(|f| Location {
                path: f.path.as_str().into(),
                line: row.line.to_native() as usize,
                byte: None,
            });
            let entry = mixins
                .entry(row.from.as_str().into())
                .or_insert_with(|| (loc, BTreeSet::new()));
            entry.1.insert(format!("inherits:{}", row.to.as_str()));
        }
    }
    for (name, (location, shape)) in mixins {
        manifest.insert(
            ("mixin".into(), name),
            ManifestEntry {
                value: serde_json::to_value(shape)?,
                template_lines: Vec::new(),
                declaration_locations: Vec::new(),
                location,
            },
        );
    }
    Ok(manifest)
}
