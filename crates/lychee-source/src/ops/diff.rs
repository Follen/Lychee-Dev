//! Semantic version diff between two pinned snapshots with optional filters and field-level summaries.
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

use lychee_wow_lua::analyzer::Location;

use super::*;
use crate::index::ArchivedSymbolRow;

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
    let mut page = PageBuilder::new(options.offset, options.limit)?;
    let normalized = |s: &Option<String>| {
        s.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase)
    };
    let topic = normalized(&options.topic);
    let filter = normalized(&options.filter);
    let scope = Scope {
        topic: topic.as_deref(),
        filter: filter.as_deref(),
    };
    let (mut left, mut right) = (Manifest::new(), Manifest::new());
    let templates = scope.category("xml_template");
    let mixins = scope.category("mixin");
    if scope.topic.is_none() || !(templates || mixins) {
        diff_api(before, after, &scope, &mut left, &mut right)?;
    }
    if templates {
        diff_templates(before, after, &scope, &mut left, &mut right)?;
    }
    if mixins {
        diff_mixins(before, after, &scope, &mut left, &mut right)?;
    }
    let keys: BTreeSet<_> = left.keys().chain(right.keys()).collect();
    for key @ (category, name) in keys {
        let left_entry = left.get(key);
        let right_entry = right.get(key);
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
            before: left_entry.map(|e| e.located_value()),
            after: right_entry.map(|e| e.located_value()),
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

fn json_items(value: Option<&Value>) -> impl Iterator<Item = &Value> {
    value.and_then(Value::as_array).into_iter().flatten()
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
                    for field in ["inherits", "mixins"] {
                        let names = |value| {
                            json_items(value)
                                .flat_map(|frame| json_items(frame.get(field)))
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        };
                        if let Some(delta) = diff_sets(field, &names(before), &names(after)) {
                            parts.push(delta);
                        }
                    }
                }
                "mixin" => {
                    let set = |v: Option<&Value>| -> BTreeSet<String> {
                        json_items(v)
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
                            json_items(v.and_then(|obj| obj.get("declarations")))
                                .flat_map(|decl| {
                                    json_items(decl.get(section)).filter_map(|slot| {
                                        let n = slot.get("name")?.as_str()?;
                                        let ty = slot
                                            .get("lua_type")
                                            .and_then(Value::as_str)
                                            .unwrap_or("");
                                        let opt = if slot.get("nilable") == Some(&Value::Bool(true))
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
    let mut items = Vec::new();
    let mut extra = 0;
    for (prefix, mut difference) in [('+', right.difference(left)), ('-', left.difference(right))] {
        items.extend(difference.by_ref().take(6).map(|s| format!("{prefix}{s}")));
        extra += difference.count();
    }
    if extra > 0 {
        items.push(format!("(+{extra} more)"));
    }
    Some(format!("{label}: {}", items.join(", ")))
}

#[derive(Debug)]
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

type Manifest = BTreeMap<(String, String), Arc<ManifestEntry>>;

struct Scope<'a> {
    topic: Option<&'a str>,
    filter: Option<&'a str>,
}

impl Scope<'_> {
    fn category(&self, category: &str) -> bool {
        self.topic
            .is_none_or(|topic| category_matches_topic(category, topic))
    }

    fn name(&self, name: &str) -> bool {
        self.filter.is_none_or(|filter| {
            name.as_bytes()
                .windows(filter.len())
                .any(|s| s.eq_ignore_ascii_case(filter.as_bytes()))
        })
    }
}

/// The archive already orders postings by key. Retain their ordinals and the
/// differences against the most recent revision; subsequent filters and pages
/// can use those ordinals without reopening unchanged XML or API declarations.
#[derive(Debug, Default)]
pub(crate) struct DiffIndex {
    api: Section,
    xml: Section,
    members: Section,
    parents: Section,
    entries: Mutex<BTreeMap<(String, String), Arc<ManifestEntry>>>,
}

type Project = fn(&SnapshotFile, usize) -> Option<(&str, &str, &[u8])>;
type Changes = Arc<[(bool, usize)]>;

#[derive(Debug, Default)]
struct Section {
    rows: OnceLock<Vec<usize>>,
    previous: Mutex<Option<(blake3::Hash, Changes)>>,
}

impl Section {
    fn ordinals(
        &self,
        index: &SnapshotFile,
        len: fn(&SnapshotFile) -> usize,
        project: Project,
    ) -> &[usize] {
        self.rows.get_or_init(|| {
            (0..len(index))
                .filter(|&id| project(index, id).is_some())
                .collect()
        })
    }
}

fn changed_section<'a>(
    before: &'a SnapshotFile,
    after: &'a SnapshotFile,
    slot: fn(&DiffIndex) -> &Section,
    len: fn(&SnapshotFile) -> usize,
    project: Project,
    mut touched: impl FnMut(&'a str, &'a str),
) {
    let (left, right) = (slot(&before.diff), slot(&after.diff));
    let prior = left
        .previous
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|(digest, _)| *digest == after.digest())
        .map(|(_, rows)| Arc::clone(rows));
    let changed = prior.unwrap_or_else(|| {
        let postings =
            |index: &'a SnapshotFile, &id: &usize| project(index, id).map(|row| (row, id));
        let mut a = left
            .ordinals(before, len, project)
            .iter()
            .filter_map(|id| postings(before, id))
            .peekable();
        let mut b = right
            .ordinals(after, len, project)
            .iter()
            .filter_map(|id| postings(after, id))
            .peekable();
        let mut changed = Vec::new();
        while let (Some(&((x, xt, xb), i)), Some(&((y, yt, yb), j))) = (a.peek(), b.peek()) {
            match x.cmp(y) {
                Ordering::Less => {
                    changed.push((false, i));
                    a.next();
                }
                Ordering::Greater => {
                    changed.push((true, j));
                    b.next();
                }
                Ordering::Equal => {
                    if xt != yt || xb != yb {
                        changed.extend([(false, i), (true, j)]);
                    }
                    a.next();
                    b.next();
                }
            }
        }
        changed.extend(a.map(|(_, i)| (false, i)));
        changed.extend(b.map(|(_, i)| (true, i)));
        let changed: Changes = changed.into();
        *left.previous.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((after.digest(), Arc::clone(&changed)));
        changed
    });
    for &(right, id) in changed.iter() {
        if let Some((key, tag, _)) = project(if right { after } else { before }, id) {
            touched(key, tag);
        }
    }
}

fn named_symbols<'a>(
    index: &'a SnapshotFile,
    name: &'a str,
) -> impl Iterator<Item = &'a ArchivedSymbolRow> {
    let symbols = index.symbols();
    let start = symbols.partition_point(|row| row.name.as_str() < name);
    symbols[start..]
        .iter()
        .take_while(move |row| row.name.as_str() == name)
}

fn diff_api(
    before: &SnapshotFile,
    after: &SnapshotFile,
    scope: &Scope<'_>,
    left: &mut Manifest,
    right: &mut Manifest,
) -> Result<()> {
    let mut keys = BTreeSet::new();
    changed_section(
        before,
        after,
        |d| &d.api,
        |i| i.symbols().len(),
        |index, id| {
            let row = &index.symbols()[id];
            let api = row.api.as_ref()?.to_native();
            (row.kind != "namespace")
                .then(|| (row.name.as_str(), row.kind.as_str(), index.api_bytes(api)))
        },
        |name, kind| {
            if scope.category(kind) && scope.name(name) {
                keys.insert((kind, name));
            }
        },
    );
    for (kind, name) in keys {
        for (index, manifest) in [(before, &mut *left), (after, &mut *right)] {
            let key = (kind.to_owned(), name.to_owned());
            let cached = index
                .diff
                .entries
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&key)
                .cloned();
            let entry = if let Some(cached) = cached {
                cached
            } else {
                let entries = named_symbols(index, name)
                    .filter(|row| row.kind.as_str() == kind)
                    .filter_map(|row| row.api.as_ref())
                    .map(|id| index.api_at(id.to_native() as usize))
                    .collect::<Result<Vec<_>>>()?;
                if entries.is_empty() {
                    continue;
                }
                let entry = Arc::new(api_entry(entries)?);
                index
                    .diff
                    .entries
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key.clone(), Arc::clone(&entry));
                entry
            };
            manifest.insert(key, entry);
        }
    }
    Ok(())
}

fn api_entry(entries: Vec<ApiRecord>) -> Result<ManifestEntry> {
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
    Ok(ManifestEntry {
        value: serde_json::json!({"declarations": entries, "security": security}),
        template_lines: Vec::new(),
        declaration_locations,
        location,
    })
}

fn diff_templates(
    before: &SnapshotFile,
    after: &SnapshotFile,
    scope: &Scope<'_>,
    left: &mut Manifest,
    right: &mut Manifest,
) -> Result<()> {
    let mut paths = BTreeSet::new();
    changed_section(
        before,
        after,
        |d| &d.xml,
        SnapshotFile::file_count,
        |index, id| {
            let file = &index.files()[id];
            (Topic::from(&file.topic) == Topic::Xml)
                .then(|| (file.path.as_str(), "", file.bytes.as_slice()))
        },
        |path, _| {
            paths.insert(path);
        },
    );
    if paths.is_empty() {
        return Ok(());
    }
    // Every named virtual template has a declaration in the symbol index. Look
    // up its other defining files too, so unchanged variants and locations survive.
    let mut names = BTreeSet::new();
    for index in [before, after] {
        for row in index.symbols() {
            if row.kind.as_str() == "template"
                && paths.contains(index.files()[row.file.to_native() as usize].path.as_str())
                && scope.name(row.name.as_str())
            {
                names.insert(row.name.as_str());
            }
        }
    }
    for (index, manifest) in [(before, left), (after, right)] {
        let files: BTreeSet<_> = names
            .iter()
            .flat_map(|name| named_symbols(index, name))
            .filter(|row| row.kind.as_str() == "template")
            .map(|row| row.file.to_native() as usize)
            .collect();
        template_entries(index, files, &names, manifest)?;
    }
    Ok(())
}

fn template_entries(
    index: &SnapshotFile,
    files: BTreeSet<usize>,
    names: &BTreeSet<&str>,
    manifest: &mut Manifest,
) -> Result<()> {
    let mut templates = BTreeMap::<String, Vec<(Value, Location, usize)>>::new();
    for file in files {
        let file = &index.files()[file];
        let doc = Document::new(file.bytes.as_slice().to_vec());
        let xml = lychee_wow_lua::xml::parse_xml(&doc);
        for mut frame in xml
            .frames
            .into_iter()
            .filter(|frame| frame.virtual_template && !frame.template_child)
        {
            if let Some(name) = &frame.name
                && names.contains(name.as_str())
            {
                let loc = Location {
                    path: file.path.as_str().into(),
                    line: frame.line,
                    byte: None,
                };
                let end_line = frame.end_line;
                frame.line = 0;
                frame.end_line = 0;
                templates.entry(name.clone()).or_default().push((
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
            Arc::new(ManifestEntry {
                value: Value::Array(variants),
                template_lines: positions,
                declaration_locations: Vec::new(),
                location,
            }),
        );
    }
    Ok(())
}

fn is_mixin_edge(index: &SnapshotFile, row: &crate::index::ArchivedEdgeRow) -> bool {
    row.kind == 3
        && row.from.as_str() != "<file>"
        && Topic::from(&index.files()[row.file.to_native() as usize].topic) == Topic::Lua
}

fn diff_mixins(
    before: &SnapshotFile,
    after: &SnapshotFile,
    scope: &Scope<'_>,
    left: &mut Manifest,
    right: &mut Manifest,
) -> Result<()> {
    let mut names = BTreeSet::new();
    changed_section(
        before,
        after,
        |d| &d.members,
        |i| i.symbols().len(),
        |index, id| {
            let row = &index.symbols()[id];
            let name = row.name.as_str();
            let base = name.split_once('.').map_or(name, |(base, _)| base);
            (Topic::from(&row.topic) == Topic::Lua
                && row.kind != "assignment"
                && base.ends_with("Mixin"))
            .then_some((name, base, &[]))
        },
        |_, base| {
            if scope.name(base) {
                names.insert(base);
            }
        },
    );
    changed_section(
        before,
        after,
        |d| &d.parents,
        |i| i.edges().len(),
        |index, id| {
            let edge = &index.edges()[id];
            is_mixin_edge(index, edge).then(|| (edge.to.as_str(), edge.from.as_str(), &[][..]))
        },
        |_, from| {
            if scope.name(from) {
                names.insert(from);
            }
        },
    );
    if !names.is_empty() {
        mixin_entries(before, &names, left)?;
        mixin_entries(after, &names, right)?;
    }
    Ok(())
}

fn mixin_entries(
    index: &SnapshotFile,
    names: &BTreeSet<&str>,
    manifest: &mut Manifest,
) -> Result<()> {
    let files = index.files();
    let mut mixins = BTreeMap::<String, (Option<Location>, BTreeSet<String>)>::new();
    for &wanted in names {
        if !wanted.ends_with("Mixin") || wanted.contains('.') {
            continue;
        }
        let prefix = format!("{wanted}.");
        let start = index
            .symbols()
            .partition_point(|row| row.name.as_str() < prefix.as_str());
        let members = index.symbols()[start..]
            .iter()
            .take_while(|row| row.name.as_str().starts_with(&prefix));
        for row in named_symbols(index, wanted).chain(members).filter(|row| {
            Topic::from(&row.topic) == Topic::Lua && row.kind.as_str() != "assignment"
        }) {
            let name = row.name.as_str();
            let (base, member) = name.split_once('.').unwrap_or((name, ""));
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
    let lookup = lookups(index);
    for name in names {
        for row in lookup
            .outgoing(index, name)
            .map(|id| &index.edges()[id])
            .filter(|row| is_mixin_edge(index, row))
        {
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
            Arc::new(ManifestEntry {
                value: serde_json::to_value(shape)?,
                template_lines: Vec::new(),
                declaration_locations: Vec::new(),
                location,
            }),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Snapshot;

    #[test]
    fn diff_postings_follow_the_compared_revision_and_current_filter() {
        let dir = tempfile::tempdir().unwrap();
        let snapshot = |member: &str| {
            let path = dir.path().join(member);
            Snapshot::build(
                member,
                vec![(
                    "Main.lua".into(),
                    format!("function TestMixin:{member}() end").into_bytes(),
                )],
            )
            .unwrap()
            .publish(&path)
            .unwrap();
            SnapshotFile::open(&path).unwrap()
        };
        let a = snapshot("Old");
        let b = snapshot("New");
        let c = snapshot("Other");
        for (after, member) in [(&b, "New"), (&c, "Other"), (&b, "New")] {
            let empty = diff_with(
                &a,
                after,
                &DiffOptions {
                    filter: Some("Absent".into()),
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(empty.changes.items.is_empty());
            let full = diff(&a, after, 0, None).unwrap();
            assert_eq!(
                full.changes.items[0].after,
                Some(serde_json::json!([format!("member:{member}")]))
            );
        }
    }

    #[test]
    fn adding_variants_retains_the_definitions_in_unchanged_files() {
        let dir = tempfile::tempdir().unwrap();
        let lua = |member: &str| {
            format!(
                r#"function TwinMixin:{member}() end
APIDocumentation:AddDocumentationTable({{ Namespace = "C_Test", Functions = {{{{
    Name = "Twin", Type = "Function", Arguments = {{{{ Name = "{member}", Type = "number" }}}}
}}}} }})"#
            )
            .into_bytes()
        };
        let xml = |base| {
            format!(r#"<Ui><Frame name="Tw&#105;n" virtual="true" inherits="{base}"/></Ui>"#)
                .into_bytes()
        };
        let shared = vec![
            ("Shared.lua".into(), lua("Common")),
            ("Shared.xml".into(), xml("Common")),
        ];
        let open = |revision, files| {
            let path = dir.path().join(revision);
            Snapshot::build(revision, files)
                .unwrap()
                .publish(&path)
                .unwrap();
            SnapshotFile::open(&path).unwrap()
        };
        let before = open("before", shared.clone());
        let mut extra = shared;
        extra.extend([
            ("Extra.lua".into(), lua("Extra")),
            ("Extra.xml".into(), xml("Extra")),
        ]);
        let after = open("after", extra);

        let result = diff_with(
            &before,
            &after,
            &DiffOptions {
                filter: Some(" tWiN ".into()),
                ..DiffOptions::default()
            },
        )
        .unwrap();
        let items = &result.changes.items;
        assert_eq!(items.len(), 3);
        assert!(items.iter().all(|c| c.change_kind == ChangeKind::Modified));
        assert_eq!(items[0].category, "function");
        assert_eq!(
            items[0].before.as_ref().unwrap()["declarations"][0]["path"],
            "Shared.lua"
        );
        assert_eq!(
            items[0].after.as_ref().unwrap()["declarations"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(items[1].category, "mixin");
        assert_eq!(
            items[1].after,
            Some(serde_json::json!(["member:Common", "member:Extra"]))
        );
        assert_eq!(items[2].category, "xml_template");
        assert_eq!(
            items[2].before_location.as_ref().unwrap().path,
            "Shared.xml"
        );
        assert_eq!(
            items[2].after.as_ref().unwrap().as_array().unwrap().len(),
            2
        );
    }
}
