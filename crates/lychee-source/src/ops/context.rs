//! Concept-centric source context: API signatures, types, predicates, inline definitions, and diversified examples.
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use lychee_wow_lua::{api_doc::extract_api, builtins, widgets};

use super::*;

const MAX_RELATED_EVENTS: usize = 15;
const MAX_DEFINITION_LINES: usize = 25;
const MAX_DEFINITIONS: usize = 5;
const MAX_TYPE_FIELDS: usize = 30;
const TRUNCATED_TYPE_FIELDS: usize = 25;
const MAX_NAMESPACE_ITEMS: usize = 20;
const MAX_NAMESPACE_TYPES: usize = 2;
const MAX_NAMESPACE_TYPE_FIELDS: usize = 10;

/// Select a symbol and bound the number of usage examples.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ContextQuery {
    pub name: String,
    pub product: Option<ProductId>,
    pub examples: Option<usize>,
    pub flow: bool,
}

/// Original source around a concrete usage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Usage {
    pub edge: Relationship,
    pub snippet: Inspection,
}

/// How a `source context` symbol query was resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContextResolution {
    /// Matched the requested symbol name directly in snapshot API, builtin API, or snapshot declarations.
    Exact,
    /// Resolved a deterministic alias (`Enum.*`, `Constants.*`, widget class/method, or inherited mixin method).
    Alias,
    /// No exact symbol; matched multiple qualified members (`*.<name>`).
    Ambiguous,
    /// No exact symbol; matched fallback candidate(s) (single qualified member or related templates/tables/frames).
    Fuzzy,
    /// No exact match, legal alias, or fallback candidate existed.
    NotFound,
}

/// API signature, related types, predicates, inline definitions, and real UI usages for one concept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Context {
    pub commit: String,
    pub name: String,
    pub resolution: ContextResolution,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<String>,
    pub signatures: Vec<ApiRecord>,
    pub types: Vec<ApiRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub predicates: Vec<ApiRecord>,
    pub declarations: Vec<Hit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub definitions: Vec<Inspection>,
    pub related_events: Vec<String>,
    pub examples: Vec<Usage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    pub flow: Option<FlowReport>,
    pub flow_files: Vec<String>,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub truncated_sections: Vec<String>,
    pub coverage: Coverage,
}

/// Bundle the documentation, type dependencies, secret predicates, inline definitions, and ranked Blizzard UI usage.
///
/// # Errors
/// Rejects invalid input or corrupt archive data.
pub fn context(index: &SnapshotFile, request: &ContextQuery) -> Result<Context> {
    let raw_name = request.name.trim();
    if raw_name.is_empty() {
        return Err(input_error("context symbol is empty"));
    }
    let max = request.examples.unwrap_or(5).min(25);
    let normalized = raw_name.replace(':', ".");
    let lookup = lookups(index);
    let map = index.map()?;
    let mut notes = Vec::new();
    let mut truncated_sections = BTreeSet::new();
    let resolved = resolve_context(
        index,
        &lookup,
        &map,
        &normalized,
        request,
        &mut notes,
        &mut truncated_sections,
    )?;
    let targets = resolved.targets;
    let target_set: BTreeSet<&str> = targets.iter().map(String::as_str).collect();
    let mut ids = BTreeSet::new();
    let mut is_namespace_query = false;
    for name in &targets {
        for row in named_rows(index, &map, name) {
            if let Some(required_kind) = resolved.required_api_kind
                && row.kind != required_kind
            {
                continue;
            }
            if let Some(id) = row.api.as_ref() {
                ids.insert(id.to_native());
                is_namespace_query |= row.kind == "namespace";
            }
        }
    }
    // API order is the original archive order, including stable ties in namespace truncation.
    let mut signatures = ids
        .into_iter()
        .map(|id| index.api_at(id as usize))
        .collect::<Result<Vec<_>>>()?;
    signatures.extend(
        lookup
            .builtin_api(index)
            .filter(|r| {
                target_set.contains(r.name.as_str())
                    && resolved
                        .required_api_kind
                        .is_none_or(|kind| api_kind_str(r.kind) == kind)
                    && !has_snapshot_api(index, &map, &r.name)
            })
            .cloned(),
    );
    let mut truncated = !truncated_sections.is_empty();

    let mut namespace_truncated = false;

    if is_namespace_query && signatures.len() > MAX_NAMESPACE_ITEMS {
        let total = signatures.len();
        signatures.sort_by(|a, b| (&a.name, a.line).cmp(&(&b.name, b.line)));
        signatures.truncate(MAX_NAMESPACE_ITEMS);
        truncated = true;
        namespace_truncated = true;
        truncated_sections.insert("signatures");
        let ns_label = targets.first().map_or(normalized.as_str(), String::as_str);
        notes.push(format!(
            "Namespace {ns_label} truncated to {MAX_NAMESPACE_ITEMS} of {total} functions; query {ns_label}.<Function> for details"
        ));
    }

    let mut types = Vec::new();
    let mut seen_types: BTreeSet<String> = signatures
        .iter()
        .filter(|record| {
            matches!(
                record.kind,
                ApiKind::Structure
                    | ApiKind::Enumeration
                    | ApiKind::Callback
                    | ApiKind::ScriptObject
                    | ApiKind::Constants
            )
        })
        .map(|record| record.name.clone())
        .collect();
    let mut pending: VecDeque<String> = signatures
        .iter()
        .flat_map(types_used)
        .map(str::to_owned)
        .collect();
    while let Some(name) = pending.pop_front() {
        if !seen_types.insert(name.clone()) {
            continue;
        }
        if namespace_truncated && types.len() >= MAX_NAMESPACE_TYPES {
            truncated = true;
            truncated_sections.insert("types");
            break;
        }
        if let Some(id) = named_rows(index, &map, &name)
            .iter()
            .filter(|r| {
                matches!(
                    r.kind.as_str(),
                    "structure" | "enumeration" | "callback" | "script_object" | "constants"
                )
            })
            .filter_map(|r| r.api.as_ref().map(|id| id.to_native()))
            .max()
        {
            let mut cloned = index.api_at(id as usize)?;
            let (field_limit, keep_fields) = if namespace_truncated {
                (MAX_NAMESPACE_TYPE_FIELDS, MAX_NAMESPACE_TYPE_FIELDS)
            } else {
                (MAX_TYPE_FIELDS, TRUNCATED_TYPE_FIELDS)
            };
            if cloned.fields.len() > field_limit {
                let total = cloned.fields.len();
                cloned.fields.truncate(keep_fields);
                truncated = true;
                truncated_sections.insert("types");
                notes.push(format!(
                    "{} truncated to {} of {} fields",
                    cloned.name, keep_fields, total
                ));
            }
            if !namespace_truncated {
                pending.extend(types_used(&cloned).map(str::to_owned));
            }
            types.push(cloned);
        } else if let Some(typedef) = builtins::builtin_typedef(&name) {
            types.push(typedef);
        }
    }

    // Attach SecretPredicatesDocumentation explanations for referenced security predicates.
    let predicates =
        collect_referenced_predicates(index, &lookup, &map, &signatures, &types, &target_set)?;

    let decl_layer = match resolved.resolution {
        ContextResolution::Exact | ContextResolution::Alias => MatchLayer::Exact,
        ContextResolution::Ambiguous | ContextResolution::Fuzzy | ContextResolution::NotFound => {
            MatchLayer::Declaration
        }
    };
    let mut declarations = Vec::new();
    let mut seen_decl = BTreeSet::new();
    let mut seen_namespaces = BTreeSet::new();
    for target in &targets {
        for row in named_rows(index, &map, target) {
            if let Some(required_kind) = resolved.required_api_kind
                && row.kind != required_kind
            {
                continue;
            }
            if !row_matches_product_flavor(index, row, request.product) {
                continue;
            }
            if is_noise_declaration(index, row, target) {
                continue;
            }
            if let Some(mut h) = hit(index, row, None, decl_layer) {
                if h.kind == "namespace" && !seen_namespaces.insert(h.name.clone()) {
                    continue;
                }
                if h.topic == Topic::Xml
                    && h.end_line <= h.line
                    && let Some(true_end) = xml_frame_end_line(index, &h.path, &h.name, h.line)
                {
                    h.end_line = true_end;
                }
                if seen_decl.insert((h.path.clone(), h.line, h.name.clone())) {
                    declarations.push(h);
                }
            }
        }
    }
    declarations.sort_by(|a, b| {
        (
            path_penalty(&a.path),
            kind_rank(&a.kind),
            &a.name,
            &a.path,
            a.line,
        )
            .cmp(&(
                path_penalty(&b.path),
                kind_rank(&b.kind),
                &b.name,
                &b.path,
                b.line,
            ))
    });

    if is_namespace_query && declarations.len() > MAX_NAMESPACE_ITEMS {
        declarations.truncate(MAX_NAMESPACE_ITEMS);
        truncated = true;
        truncated_sections.insert("declarations");
    }

    // Inline bounded declaration bodies (Lua up to 25 lines, XML templates with true end_line up to 25 lines).
    let mut definitions = Vec::new();
    let mut def_seen = BTreeSet::new();
    for decl in declarations.iter().filter(|d| {
        d.topic != Topic::Asset
            && (d.topic != Topic::Api || signatures.is_empty())
            && def_seen.insert((d.path.clone(), d.line))
    }) {
        if definitions.len() >= MAX_DEFINITIONS {
            truncated = true;
            truncated_sections.insert("definitions");
            break;
        }
        let true_end = decl.end_line.max(decl.line);
        let max_end = decl.line.saturating_add(MAX_DEFINITION_LINES - 1);
        let sliced = true_end > max_end;
        let end = true_end.min(max_end);
        if let Ok(mut snippet) = inspect(index, &decl.path, decl.line, end) {
            if sliced {
                snippet.truncated = true;
                truncated = true;
                truncated_sections.insert("definitions");
            }
            definitions.push(snippet);
        }
    }

    // Collect, rank, and diversify usage examples.
    let mut candidates = Vec::new();
    let mut edge_targets: Vec<&str> = targets.iter().map(String::as_str).collect();
    if resolved.resolution == ContextResolution::Alias
        && !edge_targets.contains(&normalized.as_str())
    {
        edge_targets.push(normalized.as_str());
    }
    for &target in &edge_targets {
        let edges = index.edges();
        let start = edges.partition_point(|e| e.to.as_str() < target);
        let exact_end = start + edges[start..].partition_point(|e| e.to == target);
        let namespace_prefix = format!("{target}.");
        let mut members = &edges[exact_end..];
        if signatures
            .iter()
            .any(|r| r.namespace.as_deref() == Some(target))
        {
            members =
                &members[members.partition_point(|e| e.to.as_str() < namespace_prefix.as_str())..];
        }
        for edge in edges[start..exact_end].iter().chain(
            members
                .iter()
                .take_while(|e| e.to.as_str().starts_with(&namespace_prefix)),
        ) {
            let file = index
                .files()
                .get(edge.file.to_native() as usize)
                .ok_or_else(|| invalid("reference file is outside the archive"))?;
            if Topic::from(&file.topic) == Topic::Api {
                continue;
            }
            if let Some(product) = request.product
                && !path_matches_product(file.path.as_str(), product)
            {
                continue;
            }
            let relation =
                decode_edge(edge, file).ok_or_else(|| invalid("unknown relationship encoding"))?;
            let rank = (
                path_penalty(&relation.location.path),
                usize::from(relation.from == "<file>"),
                usize::from(relation.kind != RelationshipKind::Call),
                usize::from(!relation.from.contains('.')),
            );
            candidates.push((rank, edge.file.to_native(), relation));
        }
    }
    // For resolved widget aliases (`Frame:SetPoint` -> `SimpleScriptRegionResizingAPI.SetPoint`),
    // fall back to `*.<method>` call edges when no direct qualified edges exist.
    if candidates.is_empty()
        && max > 0
        && matches!(
            resolved.resolution,
            ContextResolution::Exact | ContextResolution::Alias
        )
        && let Some(method) = std::iter::once(normalized.as_str())
            .chain(targets.iter().map(String::as_str))
            .find_map(|sym| {
                let (owner, method) = sym.split_once('.')?;
                (!method.contains('.')
                    && (widgets::canonical_widget(owner).is_some()
                        || widgets::class_widget(owner).is_some()))
                .then_some(method)
            })
    {
        for id in lookup.method_calls(index, method) {
            let edge = &index.edges()[id];
            let file = index
                .files()
                .get(edge.file.to_native() as usize)
                .ok_or_else(|| invalid("reference file is outside the archive"))?;
            if Topic::from(&file.topic) == Topic::Api {
                continue;
            }
            if !path_allowed_for_query(file.path.as_str(), request.product) {
                continue;
            }
            let relation =
                decode_edge(edge, file).ok_or_else(|| invalid("unknown relationship encoding"))?;
            let rank = (
                path_penalty(&relation.location.path),
                usize::from(relation.from == "<file>"),
                usize::from(relation.kind != RelationshipKind::Call),
                usize::from(!relation.from.contains('.')),
            );
            candidates.push((rank, edge.file.to_native(), relation));
        }
    }
    // When product was not explicitly pinned, still drop deprecated/glue/other-flavor examples
    // whenever canonical gameplay UI callers exist.
    if request.product.is_none() && candidates.iter().any(|(rank, _, _)| rank.0 == 0) {
        candidates.retain(|(rank, _, _)| rank.0 == 0);
    }
    candidates
        .sort_by(|(left, _, a), (right, _, b)| (left, &a.location).cmp(&(right, &b.location)));
    candidates.dedup_by(|(_, _, a), (_, _, b)| {
        a.location.path == b.location.path && a.location.line == b.location.line
    });
    let available = candidates.len();
    let selected = diversify_examples(candidates, max);
    if selected.len() < available {
        truncated = true;
        truncated_sections.insert("examples");
    }

    let mut examples = Vec::new();
    let mut example_scopes: Vec<(u32, String, usize)> = Vec::new();
    let mut paths = BTreeSet::new();
    for (file_id, edge) in selected {
        let path = &edge.location.path;
        let row = edge.location.line;
        let snippet = inspect(
            index,
            path,
            row.saturating_sub(3).max(1),
            row.saturating_add(4),
        )?;
        paths.insert(path.clone());
        example_scopes.push((file_id, edge.from.clone(), row));
        examples.push(Usage { edge, snippet });
    }

    // Strictly scoped related_events (<= MAX_RELATED_EVENTS, NO file-wide harvesting!).
    let mut related_events = collect_related_events(
        index,
        &lookup,
        &signatures,
        &targets,
        is_namespace_query,
        &example_scopes,
    )?;
    if related_events.len() > MAX_RELATED_EVENTS {
        related_events.truncate(MAX_RELATED_EVENTS);
        truncated_sections.insert("related_events");
        truncated = true;
    }

    if !matches!(
        resolved.resolution,
        ContextResolution::Exact | ContextResolution::Alias
    ) && let Some(replacement) = builtins::removed_global_replacement(&normalized)
    {
        notes.push(format!(
            "{normalized} was removed in modern clients; use {replacement}"
        ));
    }

    let mut flow_files = Vec::new();
    let flow = if request.flow {
        let mut units = Vec::new();
        for path in paths {
            let Some(bytes) = index.file(&path) else {
                continue;
            };
            let first = units.len();
            match path
                .rsplit('.')
                .next()
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("lua") => units.push(LuaUnit::file(path.clone(), bytes.to_vec())),
                Some("xml") => units.extend(
                    parse_xml(&Document::new(bytes.to_vec()))
                        .scripts
                        .iter()
                        .map(|script| inline_unit(&path, script)),
                ),
                _ => {}
            }
            if units.len() > first {
                flow_files.push(path);
            }
        }
        // Flow analysis can reference any callable, including ones absent from this context.
        let api = match lookup.flow_api.get() {
            Some(api) => api,
            None => {
                let all = builtins::with_builtins(index.api()?);
                lookup.flow_api.get_or_init(|| all)
            }
        };
        let mut report = analyze_flow(&units, api);
        report.findings.retain(|finding| {
            targets.iter().any(|t| {
                finding.subject.contains(t.as_str())
                    || finding
                        .chain
                        .iter()
                        .any(|step| step.detail.contains(t.as_str()))
            })
        });
        report.limited |= report.findings.len() > MAX_PAGE;
        report.findings.truncate(MAX_PAGE);
        Some(report)
    } else {
        None
    };

    if flow.as_ref().is_some_and(|report| report.limited) {
        truncated = true;
        truncated_sections.insert("flow");
    }

    Ok(Context {
        commit: index.commit().into(),
        name: resolved.name,
        resolution: resolved.resolution,
        candidates: resolved.candidates,
        signatures,
        types,
        predicates,
        declarations,
        definitions,
        related_events,
        examples,
        notes,
        flow,
        flow_files,
        truncated,
        truncated_sections: truncated_sections.into_iter().map(str::to_owned).collect(),
        coverage: index.coverage(),
    })
}

struct ResolvedContext {
    resolution: ContextResolution,
    name: String,
    targets: Vec<String>,
    candidates: Vec<String>,
    required_api_kind: Option<&'static str>,
}

fn resolve_context(
    index: &SnapshotFile,
    lookup: &Lookups,
    map: &fst::Map<&[u8]>,
    normalized: &str,
    request: &ContextQuery,
    notes: &mut Vec<String>,
    truncated_sections: &mut BTreeSet<&'static str>,
) -> Result<ResolvedContext> {
    let raw_name = request.name.trim();
    let product = request.product;
    let has_api = |name: &str| {
        named_rows(index, map, name).iter().any(|r| r.api.is_some())
            || lookup.has_builtin_api(index, name)
    };
    let has_decl = |name: &str| has_exact_declaration(index, map, name, product);

    if has_api(normalized) || has_decl(normalized) {
        return Ok(ResolvedContext {
            resolution: ContextResolution::Exact,
            name: normalized.to_owned(),
            targets: vec![normalized.to_owned()],
            candidates: Vec::new(),
            required_api_kind: None,
        });
    }

    match resolve_alias(index, lookup, map, raw_name, product)? {
        AliasOutcome::Resolved(alias) => {
            if alias.truncated {
                truncated_sections.insert("targets");
            }
            notes.push(alias.note);
            return Ok(ResolvedContext {
                resolution: ContextResolution::Alias,
                name: alias.target.clone(),
                targets: vec![alias.target],
                candidates: Vec::new(),
                required_api_kind: alias.required_api_kind,
            });
        }
        AliasOutcome::MissingMember {
            prefix,
            container,
            member,
        } => {
            notes.push(format!("{prefix}.{container} has no member `{member}`"));
            return Ok(ResolvedContext {
                resolution: ContextResolution::NotFound,
                name: normalized.to_owned(),
                targets: Vec::new(),
                candidates: Vec::new(),
                required_api_kind: None,
            });
        }
        AliasOutcome::None { truncated } => {
            if truncated {
                truncated_sections.insert("targets");
            }
        }
    }

    if !normalized.contains('.') {
        let suffix = format!(".{normalized}");
        let mut found: Vec<(usize, String)> = Vec::new();
        let mut seen_names = BTreeSet::new();
        let files = index.files();
        for rows in index.symbols().chunk_by(|a, b| a.name == b.name) {
            let name = rows[0].name.as_str();
            if name.ends_with(&suffix) {
                let Some(row) = rows
                    .iter()
                    .filter(|r| {
                        row_matches_product_flavor(index, r, product)
                            && !is_noise_declaration(index, r, name)
                    })
                    .min_by_key(|r| {
                        (
                            usize::from(!(r.api.is_some() && r.kind != "namespace")),
                            r.api.as_ref().map_or(u32::MAX, |id| id.to_native()),
                        )
                    })
                else {
                    continue;
                };
                seen_names.insert(name.to_owned());
                found.push((
                    path_penalty(files[row.file.to_native() as usize].path.as_str()),
                    name.to_owned(),
                ));
            }
        }
        for record in lookup.builtin_api(index) {
            if record.name.ends_with(&suffix) && seen_names.insert(record.name.clone()) {
                found.push((path_penalty(&record.path), record.name.clone()));
            }
        }
        if !found.is_empty() {
            found.sort();
            if found.len() > 8 {
                truncated_sections.insert("targets");
                found.truncate(8);
            }
            let candidates: Vec<String> = found.into_iter().map(|(_, name)| name).collect();
            let resolution = if candidates.len() > 1 {
                ContextResolution::Ambiguous
            } else {
                ContextResolution::Fuzzy
            };
            notes.push(format!(
                "No exact symbol `{normalized}`; matched {} qualified member(s)",
                candidates.len()
            ));
            return Ok(ResolvedContext {
                resolution,
                name: normalized.to_owned(),
                targets: candidates.clone(),
                candidates,
                required_api_kind: None,
            });
        }

        let folded = normalized.to_ascii_lowercase();
        let mut family: Vec<(usize, usize, String)> = Vec::new();
        let files = index.files();
        let mut seen_family = BTreeSet::new();
        for row in index.symbols() {
            let name = row.name.as_str();
            if name.contains('.')
                || !matches!(row.kind.as_str(), "template" | "table" | "frame")
                || !row_matches_product_flavor(index, row, product)
                || is_noise_declaration(index, row, name)
            {
                continue;
            }
            if name.to_ascii_lowercase().contains(&folded) && seen_family.insert(name.to_owned()) {
                let penalty = files
                    .get(row.file.to_native() as usize)
                    .map_or(2, |f| path_penalty(f.path.as_str()));
                family.push((penalty, name.len(), name.to_owned()));
            }
        }
        if !family.is_empty() {
            family.sort();
            if family.len() > 6 {
                truncated_sections.insert("targets");
                family.truncate(6);
            }
            let candidates: Vec<String> = family.into_iter().map(|(_, _, name)| name).collect();
            notes.push(format!(
                "No exact symbol `{normalized}`; showing related templates/mixins"
            ));
            return Ok(ResolvedContext {
                resolution: ContextResolution::Fuzzy,
                name: normalized.to_owned(),
                targets: candidates.clone(),
                candidates,
                required_api_kind: None,
            });
        }
    }

    Ok(ResolvedContext {
        resolution: ContextResolution::NotFound,
        name: normalized.to_owned(),
        targets: Vec::new(),
        candidates: Vec::new(),
        required_api_kind: None,
    })
}

fn collect_referenced_predicates(
    index: &SnapshotFile,
    lookup: &Lookups,
    map: &fst::Map<&[u8]>,
    signatures: &[ApiRecord],
    types: &[ApiRecord],
    targets: &BTreeSet<&str>,
) -> Result<Vec<ApiRecord>> {
    let mut keys: BTreeSet<String> = targets.iter().map(|s| (*s).to_owned()).collect();
    for record in signatures.iter().chain(types) {
        keys.extend(record.security.keys().cloned());
        for slot in record
            .arguments
            .iter()
            .chain(&record.returns)
            .chain(&record.payload)
            .chain(&record.fields)
        {
            keys.extend(slot.security.keys().cloned());
        }
    }
    let mut pool = Vec::new();
    if lookup.has_predicates(index) {
        let ids: BTreeSet<_> = keys
            .iter()
            .flat_map(|key| named_rows(index, map, key))
            .filter(|r| r.kind == "predicate")
            .filter_map(|r| r.api.as_ref().map(|id| id.to_native()))
            .collect();
        for id in ids {
            pool.push(index.api_at(id as usize)?);
        }
    } else {
        // Snapshots built before predicate indexing still contain the documentation file.
        for file in index.files().iter().filter(|f| {
            f.path
                .as_str()
                .ends_with("SecretPredicatesDocumentation.lua")
        }) {
            let doc = Document::new(file.bytes.as_slice().to_vec());
            pool.extend(
                extract_api(file.path.as_str(), &doc)
                    .records
                    .into_iter()
                    .filter(|r| r.kind == ApiKind::Predicate),
            );
        }
    }
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for pred in pool {
        if keys.contains(&pred.name) && seen.insert(pred.name.clone()) {
            out.push(pred);
        }
    }
    Ok(out)
}

fn xml_frame_end_line(index: &SnapshotFile, path: &str, name: &str, line: usize) -> Option<usize> {
    let bytes = index.file(path)?;
    let xml = parse_xml(&Document::new(bytes.to_vec()));
    xml.frames
        .iter()
        .find(|frame| {
            frame.line == line
                && (frame.name.as_deref() == Some(name)
                    || frame
                        .parent
                        .as_deref()
                        .zip(frame.parent_key.as_deref())
                        .is_some_and(|(p, k)| format!("{p}.{k}") == name))
        })
        .map(|frame| frame.end_line.max(frame.line))
}

type RankedUsage = ((usize, usize, usize, usize), u32, Relationship);

fn diversify_examples(candidates: Vec<RankedUsage>, max: usize) -> Vec<(u32, Relationship)> {
    let mut chosen = Vec::with_capacity(max);
    let mut seen_addons = BTreeSet::new();
    let mut per_file = BTreeMap::<String, usize>::new();
    let mut deferred = Vec::new();
    for (_, file_id, rel) in candidates {
        let addon = addon_bucket(&rel.location.path);
        if chosen.len() < max && seen_addons.insert(addon) {
            *per_file.entry(rel.location.path.clone()).or_default() += 1;
            chosen.push((file_id, rel));
        } else {
            deferred.push((file_id, rel));
        }
    }
    for (file_id, rel) in deferred {
        if chosen.len() >= max {
            break;
        }
        let count = per_file.entry(rel.location.path.clone()).or_default();
        if *count < 2 {
            *count += 1;
            chosen.push((file_id, rel));
        }
    }
    chosen
}

fn addon_bucket(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() >= 3 && parts[0].eq_ignore_ascii_case("Interface") {
        parts[2].to_owned()
    } else {
        parts.first().copied().unwrap_or(path).to_owned()
    }
}

#[derive(Deserialize)]
pub(super) struct DocumentedEvent {
    name: String,
    namespace: Option<String>,
    system: Option<String>,
}

impl Lookups {
    fn documented_events(&self, index: &SnapshotFile) -> Result<&[DocumentedEvent]> {
        if let Some(events) = self.events.get() {
            return Ok(events);
        }
        let mut ids: Vec<_> = index
            .symbols()
            .iter()
            .filter(|r| r.kind == "event")
            .filter_map(|r| r.api.as_ref().map(|id| id.to_native()))
            .collect();
        ids.sort_unstable();
        let events = ids
            .into_iter()
            .map(|id| Ok(serde_json::from_slice(index.api_bytes(id))?))
            .collect::<Result<_>>()?;
        Ok(self.events.get_or_init(|| events))
    }
}

fn collect_related_events(
    index: &SnapshotFile,
    lookup: &Lookups,
    signatures: &[ApiRecord],
    targets: &[String],
    is_namespace_query: bool,
    example_scopes: &[(u32, String, usize)],
) -> Result<Vec<String>> {
    let documented = lookup.documented_events(index)?;
    let mut events = BTreeSet::new();
    let target_set: BTreeSet<&str> = targets.iter().map(String::as_str).collect();
    let sig_namespaces: BTreeSet<&str> = signatures
        .iter()
        .filter_map(|r| r.namespace.as_deref())
        .collect();
    let sig_systems: BTreeSet<&str> = signatures
        .iter()
        .filter_map(|r| r.system.as_deref())
        .collect();

    // 1. Direct API-documented events: only include system/namespace events when small or directly matching tokens.
    let ns_events: Vec<&str> = documented
        .iter()
        .filter(|r| {
            r.namespace
                .as_deref()
                .is_some_and(|ns| target_set.contains(ns) || sig_namespaces.contains(ns))
        })
        .map(|r| r.name.as_str())
        .collect();
    if is_namespace_query || ns_events.len() <= MAX_RELATED_EVENTS {
        for ev in ns_events {
            events.insert(ev.to_owned());
        }
    }

    if events.len() <= MAX_RELATED_EVENTS {
        let sys_events: Vec<&str> = documented
            .iter()
            .filter(|r| {
                r.system
                    .as_deref()
                    .is_some_and(|sys| sig_systems.contains(sys))
            })
            .map(|r| r.name.as_str())
            .collect();
        if sys_events.len() <= MAX_RELATED_EVENTS {
            for ev in sys_events {
                if events.len() > MAX_RELATED_EVENTS {
                    break;
                }
                events.insert(ev.to_owned());
            }
        } else {
            // Large system (e.g. UnitDocumentation with 140+ events): match by stem tokens.
            let tokens = stem_tokens(targets);
            let mut scored: Vec<(usize, &str)> = sys_events
                .into_iter()
                .filter_map(|ev| {
                    let ev_lower = ev.to_ascii_lowercase();
                    let hits = tokens
                        .iter()
                        .filter(|tok| ev_lower.contains(tok.as_str()))
                        .count();
                    (hits > 0).then_some((hits, ev))
                })
                .collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
            for (_, ev) in scored {
                if events.len() > MAX_RELATED_EVENTS {
                    break;
                }
                events.insert(ev.to_owned());
            }
        }
    }

    // 2. Scoped example co-occurrence: ONLY events registered in the SAME function or within 15 lines.
    if events.len() <= MAX_RELATED_EVENTS && !example_scopes.is_empty() {
        let scope_files: BTreeSet<u32> = example_scopes.iter().map(|(f, _, _)| *f).collect();
        // Preserve archive order because we stop at the first MAX_RELATED_EVENTS + 1 distinct names.
        let registrations = lookup.registrations(index);
        let mut ids: Vec<u32> = scope_files
            .iter()
            .flat_map(|&f| registrations.for_file(f as usize))
            .copied()
            .collect();
        ids.sort_unstable();
        for id in ids {
            let edge = &index.edges()[id as usize];
            let ev = edge.to.as_str();
            if ev.starts_with('<') || is_script_handler_name(ev) {
                continue;
            }
            let edge_file = edge.file.to_native();
            let edge_line = edge.line.to_native() as usize;
            let edge_from = edge.from.as_str();
            let same_scope = example_scopes.iter().any(|(f, from, line)| {
                *f == edge_file
                    && if from != "<file>" {
                        edge_from == from.as_str()
                    } else {
                        edge_from == "<file>" && edge_line.abs_diff(*line) <= 15
                    }
            });
            if same_scope {
                events.insert(ev.to_owned());
                if events.len() > MAX_RELATED_EVENTS {
                    break;
                }
            }
        }
    }

    Ok(events.into_iter().collect())
}

fn stem_tokens(targets: &[String]) -> Vec<String> {
    let mut tokens = Vec::new();
    for target in targets {
        let leaf = target.rsplit('.').next().unwrap_or(target);
        let mut word = String::new();
        for ch in leaf.chars() {
            if ch == '_' {
                if word.len() >= 3 {
                    tokens.push(word.to_ascii_lowercase());
                }
                word.clear();
                continue;
            }
            if ch.is_ascii_uppercase()
                && !word.is_empty()
                && word.chars().last().is_some_and(char::is_lowercase)
            {
                if word.len() >= 3 {
                    tokens.push(word.to_ascii_lowercase());
                }
                word.clear();
            }
            word.push(ch);
        }
        if word.len() >= 3 {
            tokens.push(word.to_ascii_lowercase());
        }
    }
    tokens.retain(|tok| {
        !matches!(
            tok.as_str(),
            "get" | "set" | "info" | "data" | "from" | "with" | "for" | "api" | "simple"
        )
    });
    tokens.sort();
    tokens.dedup();
    tokens
}

fn is_script_handler_name(name: &str) -> bool {
    matches!(
        name,
        "OnLoad"
            | "OnEvent"
            | "OnUpdate"
            | "OnShow"
            | "OnHide"
            | "OnClick"
            | "OnEnter"
            | "OnLeave"
            | "OnSizeChanged"
            | "OnDragStart"
            | "OnDragStop"
            | "OnMouseDown"
            | "OnMouseUp"
    )
}

fn types_used(record: &ApiRecord) -> impl Iterator<Item = &str> {
    record
        .arguments
        .iter()
        .chain(&record.returns)
        .chain(&record.fields)
        .chain(&record.payload)
        .flat_map(|slot| std::iter::once(slot.lua_type.as_str()).chain(slot.inner_type.as_deref()))
}
