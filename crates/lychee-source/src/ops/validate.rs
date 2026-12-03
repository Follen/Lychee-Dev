//! Addon validation against one pinned snapshot and product.
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use lychee_wow_lua::{
    analyzer::{Confidence, Diagnostic, GlobalEnv, GlobalsMode, check_load_order},
    builtins,
    flow::{FlowOptions, analyze_flow_with},
    toc::resolve_load_path,
    widgets,
};

use super::*;
use rayon::prelude::*;

/// Pin one product, optional TOC and interface in a validation request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ValidateTarget {
    pub product: ProductId,
    pub manifest: Option<String>,
    pub interface: Option<u32>,
}

/// Shared validation switches for one target or a product matrix.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ValidateOptions {
    pub flow: bool,
}

/// Extended validation switches allowing opt-in full AST analysis and unknown flow boundaries.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ValidateDetail {
    pub flow: bool,
    pub include_analysis: bool,
    pub include_unknown_flow: bool,
    #[serde(default)]
    pub globals_mode: GlobalsMode,
    #[serde(skip)]
    pub global_strings: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_locale: Option<String>,
}

impl From<&ValidateOptions> for ValidateDetail {
    fn from(options: &ValidateOptions) -> Self {
        Self {
            flow: options.flow,
            ..Self::default()
        }
    }
}

/// One compatibility issue tied to the affected input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ValidationIssue {
    pub code: String,
    pub path: String,
    pub line: usize,
    pub detail: String,
}

/// Addon validation for one client against a fixed revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Validation {
    pub product: ProductId,
    pub commit: String,
    pub manifest: String,
    pub closure: LoadClosure,
    pub diagnostics: Vec<Diagnostic>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analysis: Option<Analysis>,
    pub issues: Vec<ValidationIssue>,
    pub unresolved: Vec<Relationship>,
    pub flow: Option<FlowReport>,
    pub coverage: Coverage,
}

/// Validate all effective load units against one client or repeat for a matrix.
///
/// # Errors
/// Rejects invalid manifest selection or unreadable metadata.
pub fn validate(
    addon: &AddonTree,
    index: &SnapshotFile,
    target: &ValidateTarget,
    options: &ValidateOptions,
) -> Result<Validation> {
    validate_with(addon, index, target, &ValidateDetail::from(options))
}

/// Validate with explicit verbosity and flow-reporting switches.
///
/// # Errors
/// Rejects invalid manifest selection or unreadable metadata.
pub fn validate_with(
    addon: &AddonTree,
    index: &SnapshotFile,
    target: &ValidateTarget,
    options: &ValidateDetail,
) -> Result<Validation> {
    validate_with_interfaces(
        addon,
        index,
        target,
        options,
        product_interfaces(target.product),
    )
}

/// Validate against a release channel's interface list. An empty list derives the
/// interface from Blizzard manifests in the selected snapshot (PTR and Beta).
///
/// # Errors
/// Rejects invalid manifests or unreadable snapshot metadata.
pub fn validate_with_interfaces(
    addon: &AddonTree,
    index: &SnapshotFile,
    target: &ValidateTarget,
    options: &ValidateDetail,
    interfaces: &[u32],
) -> Result<Validation> {
    let docs = addon
        .files
        .iter()
        .map(|(path, bytes)| (path.clone(), Document::new(bytes.clone())))
        .collect();
    validate_prepared(addon, &docs, index, target, options, interfaces)
}

/// Validate a product matrix with a separately pinned snapshot per product.
///
/// # Errors
/// Returns an error if a target's chosen manifest or snapshot is invalid.
pub fn validate_matrix(
    addon: &AddonTree,
    targets: &[(&ValidateTarget, &SnapshotFile)],
    options: &ValidateOptions,
) -> Result<Vec<Validation>> {
    let detail = ValidateDetail::from(options);
    let docs = addon
        .files
        .iter()
        .map(|(path, bytes)| (path.clone(), Document::new(bytes.clone())))
        .collect();
    targets
        .iter()
        .map(|(target, index)| {
            validate_prepared(
                addon,
                &docs,
                index,
                target,
                &detail,
                product_interfaces(target.product),
            )
        })
        .collect()
}

fn product_primary_suffixes(product: ProductId) -> &'static [&'static str] {
    match product {
        ProductId::Retail => &["mainline", "standard"],
        ProductId::Classic => &["mists", "mop"],
        ProductId::ClassicEra => &["vanilla", "era", "classic"],
        ProductId::Anniversary => &["anniversary", "tbc", "bcc"],
        ProductId::Titan => &["titan", "wrath", "wotlkc", "wotlk"],
        ProductId::Forever => &["forever", "camelot"],
    }
}

fn product_fallback_suffixes(product: ProductId) -> &'static [&'static str] {
    match product {
        ProductId::Retail => &[],
        ProductId::Classic | ProductId::Anniversary | ProductId::Titan => &["classic"],
        ProductId::ClassicEra => &[],
        ProductId::Forever => &["mainline"],
    }
}

fn interface_major_compatible(declared: u32, target: u32) -> bool {
    let d_major = declared / 10_000;
    let t_major = target / 10_000;
    if d_major != t_major {
        return false;
    }
    // Classic Era (115xx) and Forever (160xx) both have major 1; keep them distinct.
    if d_major == 1 {
        return (declared / 100) == (target / 100);
    }
    true
}

fn match_suffixes(manifests: &[&String], tags: &[&str]) -> Result<Option<String>> {
    for tag in tags {
        let under = format!("_{tag}.toc");
        let dash = format!("-{tag}.toc");
        let matched: Vec<_> = manifests
            .iter()
            .copied()
            .filter(|path| {
                let lower = path.to_ascii_lowercase();
                lower.ends_with(&under) || lower.ends_with(&dash)
            })
            .collect();
        match matched.as_slice() {
            [path] => return Ok(Some((*path).clone())),
            [] => {}
            _ => return Err(input_error("multiple TOCs match the selected product")),
        }
    }
    Ok(None)
}

fn choose_toc(
    addon: &AddonTree,
    docs: &BTreeMap<String, Document>,
    target: &ValidateTarget,
    interfaces: &[u32],
) -> Result<String> {
    if let Some(requested) = &target.manifest {
        return addon
            .manifests
            .iter()
            .find(|path| {
                path.eq_ignore_ascii_case(requested)
                    || path
                        .rsplit('/')
                        .next()
                        .is_some_and(|leaf| leaf.eq_ignore_ascii_case(requested))
            })
            .cloned()
            .ok_or_else(|| input_error("the selected TOC is outside the addon"));
    }

    // Prefer TOCs whose stem starts with the addon's folder name so addon-manager metadata files
    // (such as `dd_author.toc`) do not interfere with automatic manifest selection.
    let folder_matching: Vec<&String> = addon
        .manifests
        .iter()
        .filter(|path| {
            let Some((folder, leaf)) = path.rsplit_once('/') else {
                return false;
            };
            let folder = folder.rsplit('/').next().unwrap_or(folder);
            let leaf_lower = leaf.to_ascii_lowercase();
            let stem = leaf_lower.strip_suffix(".toc").unwrap_or(&leaf_lower);
            let folder_lower = folder.to_ascii_lowercase();
            stem == folder_lower
                || stem
                    .strip_prefix(&folder_lower)
                    .is_some_and(|rest| rest.starts_with('_') || rest.starts_with('-'))
        })
        .collect();
    let candidates: Vec<&String> = if folder_matching.is_empty() {
        addon.manifests.iter().collect()
    } else {
        folder_matching
    };

    let mut candidates = candidates;
    if target.product == ProductId::Classic && candidates.len() > 1 {
        candidates.retain(|path| {
            !path.to_ascii_lowercase().ends_with("_cata.toc")
                && !path.to_ascii_lowercase().ends_with("-cata.toc")
        });
    }
    if let Some(path) = match_suffixes(&candidates, product_primary_suffixes(target.product))? {
        return Ok(path);
    }

    // When multiple TOCs exist without a primary flavor suffix, match by `## Interface:`.
    if candidates.len() > 1 && !interfaces.is_empty() {
        let parsed: Vec<(&String, Vec<u32>)> = candidates
            .iter()
            .copied()
            .map(|path| {
                let declared = docs
                    .get(path)
                    .map(|doc| parse_toc(doc).interfaces)
                    .unwrap_or_default();
                (path, declared)
            })
            .collect();
        for matches in [
            |v, t| v == t,
            |v, t| v / 100 == t / 100,
            interface_major_compatible,
        ] {
            let mut matching = parsed.iter().filter(|(_, declared)| {
                declared
                    .iter()
                    .any(|v| interfaces.iter().any(|t| matches(*v, *t)))
            });
            if let (Some((path, _)), None) = (matching.next(), matching.next()) {
                return Ok((*path).clone());
            }
        }
    }

    let base = candidates.iter().copied().find(|path| {
        let Some((folder, leaf)) = path.rsplit_once('/') else {
            return false;
        };
        let folder = folder.rsplit('/').next().unwrap_or(folder);
        leaf.eq_ignore_ascii_case(&format!("{folder}.toc"))
    });
    if let Some(base) = base {
        return Ok(base.clone());
    }

    if let Some(path) = match_suffixes(&candidates, product_fallback_suffixes(target.product))? {
        return Ok(path);
    }

    if let [only] = candidates.as_slice() {
        return Ok((*only).clone());
    }
    Err(input_error(
        "no default or product-matching TOC; select one explicitly",
    ))
}

fn product_interfaces(product: ProductId) -> &'static [u32] {
    ProductCatalog::ALL
        .products
        .iter()
        .find(|spec| spec.id == product)
        .map_or(&[], |spec| spec.interfaces)
}

fn validate_prepared(
    addon: &AddonTree,
    docs: &BTreeMap<String, Document>,
    index: &SnapshotFile,
    target: &ValidateTarget,
    options: &ValidateDetail,
    fixed_interfaces: &[u32],
) -> Result<Validation> {
    let mut context = LoadContext::from(target.product);
    if let Some(locale) = &options.text_locale {
        context.text_locale = locale.clone();
    }
    let pinned_interfaces;
    let interfaces = if let Some(version) = &target.interface {
        std::slice::from_ref(version)
    } else if fixed_interfaces.is_empty() {
        pinned_interfaces = snapshot_interfaces(index, &context, target.product);
        if pinned_interfaces.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "No Blizzard TOC interface version could be derived from this snapshot. Pass --interface <VERSION>.",
            ));
        }
        &pinned_interfaces
    } else {
        fixed_interfaces
    };
    let manifest = choose_toc(addon, docs, target, interfaces)?;
    let primary_prefix = manifest
        .rsplit_once('/')
        .map(|(folder, _)| format!("{folder}/"));
    let is_primary = |path: &str| {
        primary_prefix
            .as_deref()
            .is_none_or(|prefix| path.starts_with(prefix))
    };
    let mut closure = load_closure(&manifest, docs, &context);
    let active = active_snapshot_files(index, target.product, &context);
    let mut api = index.api()?;
    let documented_c_namespaces: BTreeSet<String> = api
        .iter()
        .filter_map(|record| record.namespace.as_ref())
        .filter(|ns| ns.starts_with("C_"))
        .cloned()
        .collect();
    api.retain(|record| {
        index
            .files()
            .binary_search_by(|file| file.path.as_str().cmp(&record.path))
            .is_ok_and(|id| active[id])
    });
    let mut issues = Vec::new();
    let mut issue = |code: &str, path: &str, line, detail: String| {
        issues.push(ValidationIssue {
            code: code.into(),
            path: path.into(),
            line,
            detail,
        });
    };
    let snapshot_addons = snapshot_addon_names(index);
    let mut toc_deps: BTreeSet<(String, usize, String)> = BTreeSet::new();
    let mut saved_variables = BTreeSet::new();
    for path in &closure.files {
        let Some(doc) = docs.get(path) else {
            continue;
        };
        let owned = is_primary(path);
        if owned && let Some(warning) = doc.warning() {
            issue(
                "invalid-utf8",
                path,
                warning.line,
                format!(
                    "first malformed byte at offset {}",
                    warning.zero_based_byte_offset
                ),
            );
        }
        if path.to_ascii_lowercase().ends_with(".toc") {
            let toc = parse_toc(doc);
            for dep in &toc.dependencies {
                toc_deps.insert((path.clone(), dep.line, dep.path.clone()));
            }
            for header in &toc.headers {
                if header.key.eq_ignore_ascii_case("savedvariables")
                    || header
                        .key
                        .eq_ignore_ascii_case("savedvariablespercharacter")
                {
                    for name in header
                        .value
                        .split(|c: char| c == ',' || c.is_whitespace())
                        .filter(|s| !s.is_empty())
                    {
                        saved_variables.insert(name.to_owned());
                    }
                }
            }
            if path == &manifest
                && !interfaces.is_empty()
                && !toc
                    .interfaces
                    .iter()
                    .any(|version| interfaces.contains(version))
            {
                let line = toc
                    .headers
                    .iter()
                    .find(|header| header.key.eq_ignore_ascii_case("interface"))
                    .map_or(1, |header| header.line);
                issue(
                    "interface-mismatch",
                    path,
                    line,
                    format!("declared {:?}, selected {:?}", toc.interfaces, interfaces),
                );
            }
        }
    }
    for trace in &mut closure.trace {
        if trace.status == LoadStatus::Missing
            && toc_deps.contains(&(trace.from.clone(), trace.line, trace.requested.clone()))
        {
            let dep_name = trace
                .requested
                .split('[')
                .next()
                .unwrap_or(&trace.target)
                .trim()
                .to_ascii_lowercase();
            if snapshot_addons.contains(&dep_name) || addon.sibling_addons.contains(&dep_name) {
                trace.status = LoadStatus::Loaded;
                continue;
            }
        }
        if matches!(
            trace.status,
            LoadStatus::Loaded | LoadStatus::Excluded | LoadStatus::OptionalMissing
        ) {
            continue;
        }
        if !trace.from.is_empty() && !is_primary(&trace.from) {
            continue;
        }
        let code = match trace.status {
            LoadStatus::Cycle => "load-cycle",
            LoadStatus::Duplicate => "duplicate-load",
            LoadStatus::Missing => "missing-load",
            _ => "unresolved-load",
        };
        issue(code, &trace.from, trace.line, trace.requested.clone());
    }
    let mut frames = Vec::new();
    let templates: BTreeSet<_> = closure
        .xml
        .values()
        .flat_map(|xml| &xml.frames)
        .filter(|frame| frame.virtual_template && !frame.template_child)
        .filter_map(|frame| frame.name.as_deref())
        .chain(
            index
                .symbols()
                .iter()
                .filter(|row| {
                    active[row.file.to_native() as usize]
                        && Topic::from(&row.topic) == Topic::Xml
                        && row.kind.as_str() == "template"
                })
                .map(|row| row.name.as_str()),
        )
        .collect();
    for path in &closure.files {
        if let Some(xml) = closure.xml.get(path) {
            if is_primary(path) {
                for error in &xml.errors {
                    issue("xml-syntax", path, error.line, error.message.clone());
                }
                check_templates(&xml.frames, &templates, path, &mut issue);
            }
            frames.extend(xml.frames.iter().cloned());
        }
    }
    let units: Vec<_> = closure
        .steps
        .iter()
        .filter_map(|step| match step {
            LoadStep::Lua(path) => Some(LuaUnit {
                namespace: path.split('/').next().map(str::to_owned),
                ..LuaUnit::file(path.clone(), docs.get(path)?.raw().to_vec())
            }),
            LoadStep::Inline { path, script } => Some(inline_unit(
                path,
                closure.xml.get(path)?.scripts.get(*script)?,
            )),
        })
        .collect();
    load_referenced_snapshot_frames(index, &active, &units, &mut frames)?;
    let calls: BTreeSet<String> = api
        .iter()
        .filter(|record| record.kind == ApiKind::Function)
        .map(|record| record.name.clone())
        .collect();
    let blizzard_c_calls: BTreeSet<String> = index
        .edges()
        .iter()
        .filter_map(|edge| {
            let file = edge.file.to_native() as usize;
            let name = edge.to.as_str();
            (edge.kind == 0
                && edge.confidence == 0
                && active[file]
                && name.starts_with("C_")
                && name.contains('.')
                && !index.files()[file]
                    .path
                    .as_str()
                    .to_ascii_lowercase()
                    .contains("blizzard_deprecated"))
            .then(|| name.to_owned())
        })
        .collect();
    let mut mixin_parents = BTreeMap::<String, BTreeSet<String>>::new();
    for edge in index
        .edges()
        .iter()
        .filter(|e| e.kind == 3 && active[e.file.to_native() as usize])
    {
        let (child, parent) = (edge.from.as_str(), edge.to.as_str());
        if child != "<file>" && !parent.starts_with('<') {
            mixin_parents
                .entry(child.into())
                .or_default()
                .insert(parent.into());
        }
    }
    let mut env = snapshot_global_env(index, &active, &mixin_parents);
    for path in &closure.files {
        if path.to_ascii_lowercase().ends_with(".lua")
            && let Some(doc) = docs.get(path)
        {
            if is_primary(path) {
                lychee_wow_lua::analyzer::collect_global_writes(doc.text(), &mut env);
            } else {
                let exports = lychee_wow_lua::analyzer::lua_environment(doc.text());
                env.globals.extend(exports.globals);
                for (owner, members) in exports.members {
                    env.members.entry(owner).or_default().extend(members);
                }
            }
        }
    }
    env.saved_variables = saved_variables;
    env.global_strings.clone_from(&options.global_strings);
    let analyzer = WowLuaAnalyzer::with_environment(api.clone(), frames.clone(), env)
        .with_globals_mode(options.globals_mode);
    let env = analyzer.environment();
    let mut analysis = analyzer.analyze(&units);
    let mut unresolved = std::mem::take(&mut analysis.unresolved);
    unresolved.retain(|edge| is_primary(&edge.location.path));
    let events: BTreeSet<_> = api
        .iter()
        .filter(|record| record.kind == ApiKind::Event)
        .map(|record| record.name.as_str())
        .collect();
    let addon_paths: BTreeSet<_> = units.iter().map(|unit| unit.path.as_str()).collect();
    let addon_bindings: BTreeSet<_> = analysis
        .symbols
        .iter()
        .filter(|symbol| {
            symbol
                .definition
                .as_ref()
                .is_some_and(|definition| addon_paths.contains(definition.path.as_str()))
        })
        .map(|symbol| (&symbol.location, symbol.name.as_str()))
        .collect();
    let mut deprecated_reported: BTreeSet<(String, usize, String)> = BTreeSet::new();
    for facts in &analysis.facts {
        let guards = &facts.guards;
        for edge in &facts.relationships {
            if !is_primary(&edge.location.path) {
                continue;
            }
            if edge.kind == RelationshipKind::Call
                && (edge.confidence != Confidence::Exact
                    || edge
                        .parser_offset
                        .is_some_and(|byte| guards.is_guarded(byte, &edge.to)))
            {
                continue;
            }
            if edge.kind == RelationshipKind::Call
                && !edge.to.contains('.')
                && !addon_bindings.contains(&(&edge.location, edge.to.as_str()))
                && !calls.contains(edge.to.as_str())
                && !env.globals.contains(edge.to.as_str())
                && let Some(replacement) = builtins::removed_global_replacement(&edge.to)
            {
                if deprecated_reported.insert((
                    edge.location.path.clone(),
                    edge.location.line,
                    edge.to.clone(),
                )) {
                    issue(
                        "api-deprecated",
                        &edge.location.path,
                        edge.location.line,
                        format!("{} was removed; use {replacement}", edge.to),
                    );
                }
                continue;
            }
            let code = match edge.kind {
                RelationshipKind::EventRegistration if edge.to.starts_with('<') => None,
                RelationshipKind::EventRegistration
                    if !events.is_empty() && !events.contains(edge.to.as_str()) =>
                {
                    Some("event-unavailable")
                }
                RelationshipKind::Call
                    if let Some((receiver, _)) = edge.to.split_once('.')
                        && !addon_bindings.contains(&(&edge.location, receiver))
                        && !addon_bindings.contains(&(&edge.location, edge.to.as_str()))
                        && documented_c_namespaces.contains(receiver)
                        && !calls.contains(edge.to.as_str())
                        && !blizzard_c_calls.contains(edge.to.as_str()) =>
                {
                    Some("api-unavailable")
                }
                _ => None,
            };
            if let Some(code) = code {
                issue(
                    code,
                    &edge.location.path,
                    edge.location.line,
                    edge.to.clone(),
                );
            }
        }
    }
    check_xml_mixins_and_handlers(
        &closure,
        &analysis,
        &frames,
        mixin_parents,
        env,
        &calls,
        &is_primary,
        &mut issue,
    );
    let primary_units: Vec<_> = units
        .iter()
        .filter(|unit| is_primary(&unit.path))
        .cloned()
        .collect();
    for lo in check_load_order(&primary_units) {
        issue("load-order", &lo.path, lo.line, lo.detail);
    }
    let mut diagnostics: Vec<Diagnostic> = analysis
        .facts
        .iter()
        .flat_map(|facts| facts.diagnostics.iter().cloned())
        .filter(|diag| is_primary(&diag.location.path))
        .collect();
    diagnostics.sort_by(|a, b| {
        (&a.location, &a.code, &a.message).cmp(&(&b.location, &b.code, &b.message))
    });
    diagnostics.dedup();
    unresolved.sort_by(|a, b| (&a.location, &a.to, a.kind).cmp(&(&b.location, &b.to, b.kind)));
    unresolved.dedup();
    let flow = options.flow.then(|| {
        let mut report = analyze_flow_with(
            &units,
            &api,
            &FlowOptions {
                include_unknown: options.include_unknown_flow,
                frames,
            },
        );
        report
            .findings
            .retain(|finding| is_primary(&finding.location.path));
        report
    });
    Ok(Validation {
        product: target.product,
        commit: index.commit().into(),
        manifest,
        closure,
        diagnostics,
        analysis: options.include_analysis.then_some(analysis),
        issues,
        unresolved,
        flow,
        coverage: index.coverage(),
    })
}

fn load_referenced_snapshot_frames(
    index: &SnapshotFile,
    active: &[bool],
    units: &[LuaUnit],
    frames: &mut Vec<Frame>,
) -> Result<()> {
    let mut queue: VecDeque<String> = VecDeque::new();
    let mut seen_names: BTreeSet<String> = BTreeSet::new();
    let mut push_name = |name: &str| {
        if !name.is_empty() && seen_names.insert(name.to_owned()) {
            queue.push_back(name.to_owned());
        }
    };
    for frame in frames.iter() {
        for base in &frame.inherits {
            push_name(base);
        }
        if let Some(parent) = &frame.parent {
            push_name(parent);
        }
    }
    for unit in units {
        for word in unit
            .bytes
            .split(|b| !b.is_ascii_alphanumeric() && *b != b'_')
        {
            if let Ok(name) = std::str::from_utf8(word) {
                push_name(name);
            }
        }
    }
    let map = index.map()?;
    let symbols = index.symbols();
    let files = index.files();
    let mut parsed_files: BTreeSet<usize> = BTreeSet::new();
    while let Some(name) = queue.pop_front() {
        let Some(start) = map.get(name.as_str()) else {
            continue;
        };
        let mut target_files = Vec::new();
        for row in symbols
            .iter()
            .skip(start as usize)
            .take_while(|row| row.name.as_str() == name.as_str())
        {
            if Topic::from(&row.topic) == Topic::Xml
                && matches!(row.kind.as_str(), "frame" | "template")
            {
                let fid = row.file.to_native() as usize;
                if parsed_files.insert(fid) {
                    target_files.push(fid);
                }
            }
        }
        for fid in target_files {
            let file = files
                .get(fid)
                .ok_or_else(|| invalid("XML frame file is outside the archive"))?;
            if !active[fid] {
                continue;
            }
            let doc = Document::new(file.bytes.as_slice().to_vec());
            let parsed = parse_xml(&doc);
            for frame in parsed.frames {
                for base in &frame.inherits {
                    if seen_names.insert(base.clone()) {
                        queue.push_back(base.clone());
                    }
                }
                frames.push(frame);
            }
        }
    }
    Ok(())
}

fn check_templates(
    frames: &[Frame],
    known: &BTreeSet<&str>,
    path: &str,
    issue: &mut impl FnMut(&str, &str, usize, String),
) {
    for frame in frames {
        for template in frame
            .inherits
            .iter()
            .filter(|base| !known.contains(base.as_str()))
        {
            issue("template-unavailable", path, frame.line, template.clone());
        }
    }
}

// Group Blizzard TOCs by addon. The game prefers a matching flavor suffix to
// the unsuffixed manifest and skips manifests for other clients.
fn blizzard_manifests(index: &SnapshotFile, product: ProductId) -> BTreeMap<&str, Option<usize>> {
    let tags = product_primary_suffixes(product)
        .iter()
        .chain(product_fallback_suffixes(product));
    let mut groups = BTreeMap::<&str, Option<(usize, usize)>>::new();
    for (id, file) in index
        .files()
        .iter()
        .enumerate()
        .filter(|(_, f)| Topic::from(&f.topic) == Topic::Toc)
    {
        let Some((folder, leaf)) = file.path.as_str().rsplit_once('/') else {
            continue;
        };
        let addon = folder.rsplit('/').next().unwrap_or(folder);
        let Some((stem, _)) = leaf.rsplit_once('.') else {
            continue;
        };
        if !addon.starts_with("Blizzard_") {
            continue;
        }
        let Some(suffix) = stem.get(addon.len()..) else {
            continue;
        };
        if !stem[..addon.len()].eq_ignore_ascii_case(addon)
            || !(suffix.is_empty() || suffix.starts_with(['-', '_']))
        {
            continue;
        }
        let group = groups.entry(folder).or_default();
        let priority = if suffix.is_empty() {
            product_primary_suffixes(product).len()
        } else {
            let Some(rank) = tags
                .clone()
                .position(|tag| tag.eq_ignore_ascii_case(&suffix[1..]))
            else {
                continue;
            };
            rank + usize::from(rank >= product_primary_suffixes(product).len())
        };
        if group.is_none_or(|(rank, _)| priority < rank) {
            *group = Some((priority, id));
        }
    }
    groups
        .into_iter()
        .map(|(folder, best)| (folder, best.map(|(_, id)| id)))
        .collect()
}

fn snapshot_interfaces(
    index: &SnapshotFile,
    context: &LoadContext,
    product: ProductId,
) -> Vec<u32> {
    let mut versions = BTreeSet::new();
    for id in blizzard_manifests(index, product).into_values().flatten() {
        let file = &index.files()[id];
        if path_matches_product(file.path.as_str(), product) {
            let toc = parse_toc(&Document::new(file.bytes.as_slice().to_vec()));
            if context.allows_toc(&toc) {
                versions.extend(toc.interfaces.into_iter().filter(|v| *v != 0));
            }
        }
    }
    versions.into_iter().collect()
}

fn snapshot_addon_names(index: &SnapshotFile) -> BTreeSet<String> {
    index
        .files()
        .iter()
        .filter(|file| Topic::from(&file.topic) == Topic::Toc)
        .filter_map(|file| {
            let path = file.path.as_str().to_ascii_lowercase();
            let rel = path
                .strip_prefix("interface/addons/")
                .or_else(|| path.strip_prefix("addons/"))
                .unwrap_or(&path);
            let (folder, leaf) = rel.split_once('/')?;
            (!leaf.contains('/')).then(|| folder.to_owned())
        })
        .collect()
}

fn is_lua_ident(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(|b| *b == b'_' || b.is_ascii_alphabetic())
        && name.bytes().all(|b| b == b'_' || b.is_ascii_alphanumeric())
}

/// Use the load graph when the snapshot contains a Blizzard addon manifest.
fn active_snapshot_files(
    index: &SnapshotFile,
    product: ProductId,
    context: &LoadContext,
) -> Vec<bool> {
    let files = index.files();
    let paths: BTreeMap<_, _> = files
        .iter()
        .enumerate()
        .map(|(id, f)| (f.path.as_str().to_ascii_lowercase(), id))
        .collect();
    let manifests = blizzard_manifests(index, product);
    let mut pending: Vec<_> = manifests.values().flatten().map(|&id| (id, id)).collect();
    let mut children = BTreeMap::<usize, Vec<&str>>::new();
    for edge in index.edges().iter().filter(|e| e.kind == 6) {
        children
            .entry(edge.file.to_native() as usize)
            .or_default()
            .push(edge.to.as_str());
    }
    let eligible = |path: &str| {
        if path.to_ascii_lowercase().contains("blizzard_deprecated") {
            return !matches!(product, ProductId::Retail | ProductId::Forever);
        }
        path_matches_product(path, product)
    };
    let mut active: Vec<bool> = files
        .iter()
        .map(|file| {
            let path = file.path.as_str();
            !path.to_ascii_lowercase().contains("blizzard_deprecated")
                && eligible(path)
                && !path
                    .match_indices('/')
                    .any(|(end, _)| manifests.contains_key(&path[..end]))
        })
        .collect();
    while let Some((id, manifest)) = pending.pop() {
        let path = files[id].path.as_str();
        if active[id] || !eligible(path) {
            continue;
        }
        let manifest = if Topic::from(&files[id].topic) == Topic::Toc {
            let toc = parse_toc(&Document::new(files[id].bytes.as_slice().to_vec()));
            if !context.allows_toc(&toc) {
                continue;
            }
            id
        } else {
            manifest
        };
        active[id] = true;
        for &raw in children.get(&id).into_iter().flatten() {
            let (child, status) = context.resolve_load(raw);
            if status == LoadStatus::Loaded
                && let Some(path) =
                    resolve_load_path(path, files[manifest].path.as_str(), &child, |p| {
                        paths.contains_key(&p.to_ascii_lowercase())
                    })
                && let Some(id) = paths.get(&path.to_ascii_lowercase())
            {
                pending.push((*id, manifest));
            }
        }
    }
    active
}

fn mixin_ancestors<'a>(
    start: impl Iterator<Item = &'a String>,
    parents: &'a BTreeMap<String, BTreeSet<String>>,
) -> BTreeSet<&'a String> {
    let mut pending: Vec<_> = start.collect();
    let mut seen = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if seen.insert(name)
            && let Some(bases) = parents.get(name)
        {
            pending.extend(bases);
        }
    }
    seen
}

fn snapshot_global_env(
    index: &SnapshotFile,
    active: &[bool],
    parents: &BTreeMap<String, BTreeSet<String>>,
) -> GlobalEnv {
    let files = index.files();
    let mut env = files
        .par_iter()
        .zip(active)
        .filter(|(_, active)| **active)
        .filter_map(|(file, _)| {
            let topic = Topic::from(&file.topic);
            if !matches!(topic, Topic::Lua | Topic::Xml) {
                return None;
            }
            let doc = Document::new(file.bytes.as_slice().to_vec());
            if topic == Topic::Lua {
                return Some(lychee_wow_lua::analyzer::lua_environment(doc.text()));
            }
            let xml = parse_xml(&doc);
            let mut part = GlobalEnv::default();
            part.globals.extend(
                xml.frames
                    .into_iter()
                    .filter(|f| {
                        matches!(f.tag.as_str(), "Font" | "FontFamily")
                            || (!f.virtual_template && !f.template_child)
                    })
                    .filter_map(|f| f.name)
                    .filter(|n| is_lua_ident(n)),
            );
            for script in xml.scripts {
                let inline = lychee_wow_lua::analyzer::lua_environment(&script.code);
                part.globals.extend(inline.globals);
                for (table, fields) in inline.members {
                    part.members.entry(table).or_default().extend(fields);
                }
            }
            Some(part)
        })
        .reduce(GlobalEnv::default, |mut env, part| {
            env.globals.extend(part.globals);
            for (table, fields) in part.members {
                env.members.entry(table).or_default().extend(fields);
            }
            env
        });
    for (child, bases) in parents {
        let fields: BTreeSet<_> = mixin_ancestors(bases.iter(), parents)
            .into_iter()
            .filter_map(|name| env.members.get(name))
            .flatten()
            .cloned()
            .collect();
        if !fields.is_empty() {
            env.members.entry(child.clone()).or_default().extend(fields);
        }
    }
    env
}

#[allow(clippy::too_many_arguments)]
fn check_xml_mixins_and_handlers(
    closure: &LoadClosure,
    analysis: &Analysis,
    frames: &[Frame],
    mut mixin_parents: BTreeMap<String, BTreeSet<String>>,
    env: &GlobalEnv,
    api_calls: &BTreeSet<String>,
    is_primary: &impl Fn(&str) -> bool,
    issue: &mut impl FnMut(&str, &str, usize, String),
) {
    let mut known_mixins: BTreeSet<String> = env
        .members
        .keys()
        .chain(env.globals.iter())
        .cloned()
        .collect();
    let mut methods: BTreeMap<String, BTreeSet<String>> = env.members.clone();

    for facts in &analysis.facts {
        for decl in &facts.declarations {
            if let Some((owner, member)) = decl.name.split_once('.') {
                if !member.contains('.') {
                    known_mixins.insert(owner.to_owned());
                    methods
                        .entry(owner.to_owned())
                        .or_default()
                        .insert(member.to_owned());
                }
            } else {
                known_mixins.insert(decl.name.clone());
            }
        }
        for edge in &facts.relationships {
            if edge.kind == RelationshipKind::Mixin && !edge.to.starts_with('<') {
                mixin_parents
                    .entry(edge.from.clone())
                    .or_default()
                    .insert(edge.to.clone());
            }
        }
    }
    let mut template_map: BTreeMap<&str, &Frame> = BTreeMap::new();
    for frame in frames {
        if let Some(name) = frame.name.as_deref() {
            template_map.entry(name).or_insert(frame);
        }
    }

    let resolve_methods = |start_mixins: &[String]| -> (BTreeSet<String>, bool) {
        let mut out = BTreeSet::new();
        let mut has_opaque_snapshot_mixin = false;
        for name in mixin_ancestors(start_mixins.iter(), &mixin_parents) {
            if let Some(fields) = methods.get(name) {
                out.extend(fields.iter().cloned());
            } else if env.globals.contains(name) {
                has_opaque_snapshot_mixin = true;
            }
        }
        (out, has_opaque_snapshot_mixin)
    };

    for path in &closure.files {
        if !is_primary(path) {
            continue;
        }
        let Some(xml) = closure.xml.get(path) else {
            continue;
        };
        let mut frame_by_owner: BTreeMap<String, &Frame> = BTreeMap::new();
        for frame in &xml.frames {
            for mixin in &frame.mixins {
                if !known_mixins.contains(mixin) {
                    issue("mixin-unavailable", path, frame.line, mixin.clone());
                }
            }
            let owner = frame.name.clone().or_else(|| {
                Some(format!(
                    "{}.{}",
                    frame.parent.as_ref()?,
                    frame.parent_key.as_ref()?
                ))
            });
            if let Some(owner) = owner {
                frame_by_owner.entry(owner).or_insert(frame);
            }
        }
        for handler in xml.handlers.iter().filter(|h| h.method) {
            let owner_name = handler.owner.as_deref().unwrap_or("");
            let mut effective_mixins = Vec::new();
            let mut widget_tag = "Frame";
            if let Some(frame) = frame_by_owner.get(owner_name) {
                if frame.virtual_template {
                    continue;
                }
                widget_tag = frame.tag.as_str();
                effective_mixins.extend(frame.mixins.iter().cloned());
                let mut seen_tpl = BTreeSet::new();
                let mut tpl_queue: VecDeque<&str> =
                    frame.inherits.iter().map(String::as_str).collect();
                while let Some(tpl) = tpl_queue.pop_front() {
                    if !seen_tpl.insert(tpl) {
                        continue;
                    }
                    if let Some(parent_frame) = template_map.get(tpl) {
                        effective_mixins.extend(parent_frame.mixins.iter().cloned());
                        for grand in &parent_frame.inherits {
                            tpl_queue.push_back(grand.as_str());
                        }
                    }
                }
            }
            let (available, has_opaque) = resolve_methods(&effective_mixins);
            if has_opaque || available.contains(&handler.target) {
                continue;
            }
            if let Some(widget) = widgets::canonical_widget(widget_tag)
                && widgets::resolve_method(widget, &handler.target, |q| api_calls.contains(q))
                    .is_some()
            {
                continue;
            }
            let detail = if owner_name.is_empty() {
                handler.target.clone()
            } else {
                format!("{owner_name}.{}", handler.target)
            };
            issue("handler-method-unavailable", path, handler.line, detail);
        }
    }
}

#[cfg(test)]
mod test_channel_interfaces {
    use super::*;

    #[test]
    fn empty_channel_snapshot_requires_an_interface_override() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("snapshot.lycsrc");
        crate::index::Snapshot::build("fixture", vec![])
            .unwrap()
            .publish(&path)
            .unwrap();
        let snapshot = SnapshotFile::open(&path).unwrap();
        let addon = AddonTree {
            manifests: vec!["Probe/Probe.toc".into()],
            files: [("Probe/Probe.toc".into(), b"## Interface: 130000".to_vec())].into(),
            ..AddonTree::default()
        };
        let mut target = ValidateTarget {
            product: ProductId::Retail,
            manifest: None,
            interface: None,
        };
        let options = ValidateDetail::default();
        let err = validate_with_interfaces(&addon, &snapshot, &target, &options, &[]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("--interface"));
        target.interface = Some(130000);
        assert!(validate_with_interfaces(&addon, &snapshot, &target, &options, &[]).is_ok());
    }
}
