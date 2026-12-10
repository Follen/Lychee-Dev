//! TOC metadata and deterministic addon loading.
use std::collections::{BTreeMap, BTreeSet};

use lychee_core::ProductId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    encoding::Document,
    xml::{XmlDocument, XmlStep, parse_xml},
};

/// Preferred filename suffixes in client precedence order.
pub fn product_primary_suffixes(product: ProductId) -> &'static [&'static str] {
    match product {
        ProductId::Retail => &["mainline", "standard"],
        ProductId::Classic => &["mists", "mop"],
        ProductId::ClassicEra => &["vanilla", "era", "classic"],
        ProductId::Anniversary => &["anniversary", "tbc", "bcc"],
        ProductId::Titan => &["titan", "wrath", "wotlkc", "wotlk"],
        ProductId::Forever => &["forever", "camelot"],
    }
}

/// Fallback suffixes tried after the unsuffixed addon manifest.
pub fn product_fallback_suffixes(product: ProductId) -> &'static [&'static str] {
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

fn match_suffixes<'a>(
    manifests: &[&'a str],
    tags: &[&str],
) -> Result<Option<&'a str>, &'static str> {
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
            [path] => return Ok(Some(*path)),
            [] => {}
            _ => return Err("multiple TOCs match the selected product"),
        }
    }
    Ok(None)
}

/// Select a manifest for one addon and product. Declared interfaces are read lazily,
/// only when filename precedence leaves multiple candidates.
pub fn choose_toc<'a>(
    manifests: impl IntoIterator<Item = &'a str>,
    requested: Option<&str>,
    product: ProductId,
    interfaces: &[u32],
    declared_interfaces: impl Fn(&str) -> Vec<u32>,
) -> Result<&'a str, &'static str> {
    let manifests: Vec<_> = manifests.into_iter().collect();
    if let Some(requested) = requested {
        return manifests
            .into_iter()
            .find(|path| {
                path.eq_ignore_ascii_case(requested)
                    || path
                        .rsplit('/')
                        .next()
                        .is_some_and(|leaf| leaf.eq_ignore_ascii_case(requested))
            })
            .ok_or("the selected TOC is outside the addon");
    }

    // Prefer TOCs whose stem starts with the addon's folder name so addon-manager metadata files
    // (such as `dd_author.toc`) do not interfere with automatic manifest selection.
    let folder_matching: Vec<_> = manifests
        .iter()
        .copied()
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
    let candidates = if folder_matching.is_empty() {
        manifests
    } else {
        folder_matching
    };

    let mut candidates = candidates;
    if product == ProductId::Classic && candidates.len() > 1 {
        candidates.retain(|path| {
            !path.to_ascii_lowercase().ends_with("_cata.toc")
                && !path.to_ascii_lowercase().ends_with("-cata.toc")
        });
    }
    if let Some(path) = match_suffixes(&candidates, product_primary_suffixes(product))? {
        return Ok(path);
    }

    // When multiple TOCs exist without a primary flavor suffix, match by `## Interface:`.
    if candidates.len() > 1 && !interfaces.is_empty() {
        let parsed: Vec<_> = candidates
            .iter()
            .copied()
            .map(|path| (path, declared_interfaces(path)))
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
                return Ok(*path);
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
        return Ok(base);
    }

    if let Some(path) = match_suffixes(&candidates, product_fallback_suffixes(product))? {
        return Ok(path);
    }

    if let [only] = candidates.as_slice() {
        return Ok(*only);
    }
    Err("no default or product-matching TOC; select one explicitly")
}

/// One header, retaining the original spelling and line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Header {
    pub key: String,
    pub value: String,
    pub line: usize,
}

/// One ordered load directive from a TOC or XML document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Load {
    pub path: String,
    pub line: usize,
}

impl Load {
    /// Dependency addon name for discovery, without its trailing conditions.
    pub fn dependency_name(&self) -> &str {
        self.path.split('[').next().unwrap_or_default().trim_end()
    }
}

/// A manifest's headers, client interfaces, dependency names and load list.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Toc {
    pub headers: Vec<Header>,
    pub interfaces: Vec<u32>,
    pub dependencies: Vec<Load>,
    pub optional_dependencies: Vec<Load>,
    pub loads: Vec<Load>,
}

/// Parse metadata and preserve load directives in source order.
pub fn parse_toc(document: &Document) -> Toc {
    let mut toc = Toc::default();
    for (index, raw) in document.lines().enumerate() {
        let line = index + 1;
        let raw = raw.trim();
        if let Some(header) = raw.strip_prefix("##") {
            let Some((key, value)) = header.split_once(':') else {
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            match key.to_ascii_lowercase().as_str() {
                "interface" => toc.interfaces.extend(
                    value
                        .split(',')
                        .filter_map(|part| part.trim().parse::<u32>().ok()),
                ),
                "dep" | "dependencies" | "requireddep" | "requireddeps" | "optionaldep"
                | "optionaldeps" => {
                    let entries = if key.eq_ignore_ascii_case("optionaldep")
                        || key.eq_ignore_ascii_case("optionaldeps")
                    {
                        &mut toc.optional_dependencies
                    } else {
                        &mut toc.dependencies
                    };
                    parse_dependencies(value, line, entries);
                }
                _ => {}
            }
            toc.headers.push(Header {
                key: key.into(),
                value: value.into(),
                line,
            });
        } else if !raw.is_empty() && !raw.starts_with('#') {
            toc.loads.push(Load {
                path: raw.into(),
                line,
            });
        }
    }
    toc
}

fn parse_dependencies(mut value: &str, line: usize, entries: &mut Vec<Load>) {
    let separator = |c: char| c == ',' || c.is_whitespace();
    while {
        value = value.trim_start_matches(separator);
        !value.is_empty()
    } {
        let mut end = value.find(separator).unwrap_or(value.len());
        while let Some(condition) = value[end..].trim_start().strip_prefix('[') {
            end = condition.find(']').map_or(value.len(), |close| {
                value.len() - condition.len() + close + 1
            });
        }
        entries.push(Load {
            path: value[..end].into(),
            line,
        });
        value = &value[end..];
    }
}

/// Client substitutions applied in normal in-game load mode.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LoadContext {
    pub family: String,
    pub game: String,
    #[serde(default)]
    pub text_locale: String,
}

impl From<ProductId> for LoadContext {
    fn from(product: ProductId) -> Self {
        let (family, game) = match product {
            ProductId::Retail => ("Mainline", "Standard"),
            ProductId::Classic => ("Classic", "Mists"),
            ProductId::ClassicEra => ("Classic", "Vanilla"),
            ProductId::Titan => ("Classic", "Wrath"),
            ProductId::Forever => ("Mainline", "Camelot"),
            ProductId::Anniversary => ("Classic", "TBC"),
        };
        Self {
            family: family.into(),
            game: game.into(),
            text_locale: "enUS".into(),
        }
    }
}

impl LoadContext {
    /// Whether the manifest's `## AllowLoad*` / `## ExcludeLoadGameType` headers allow loading
    /// in this client context.
    pub fn allows_toc(&self, toc: &Toc) -> bool {
        for header in &toc.headers {
            if let Some(false) = self.condition(&header.key, &header.value) {
                return false;
            }
        }
        true
    }

    /// Evaluate trailing `[AllowLoad*]` conditions and expand `[Family]` / `[Game]` placeholders
    /// for one TOC load directive.
    pub fn resolve_load(&self, raw: &str) -> (String, LoadStatus) {
        self.target(raw)
    }

    fn condition(&self, key: &str, value: &str) -> Option<bool> {
        match key.to_ascii_lowercase().as_str() {
            "allowload" => match value.trim().to_ascii_lowercase().as_str() {
                "game" | "both" => Some(true),
                "glue" => Some(false),
                _ => None,
            },
            "allowloadgametype" | "excludeloadgametype" => {
                let mut matched = false;
                let mut unknown = false;
                let tags: Vec<_> = value
                    .split(|c: char| c == ',' || c.is_whitespace())
                    .filter(|tag| !tag.is_empty())
                    .collect();
                for tag in &tags {
                    match self.matches_tag(&tag.to_ascii_lowercase()) {
                        Some(true) => matched = true,
                        Some(false) => {}
                        None => unknown = true,
                    }
                }
                (matched || (!unknown && !tags.is_empty()))
                    .then_some(matched != key.eq_ignore_ascii_case("excludeloadgametype"))
            }
            "allowloadtextlocale" => Some(
                self.text_locale.is_empty()
                    || value
                        .split(|c: char| c == ',' || c.is_whitespace())
                        .any(|tag| tag.eq_ignore_ascii_case(&self.text_locale)),
            ),
            "allowloadenvironment" => match value.trim().to_ascii_lowercase().as_str() {
                "global" | "all" => Some(true),
                _ => None,
            },
            _ => None,
        }
    }

    fn matches_tag(&self, tag: &str) -> Option<bool> {
        match tag {
            "mainline" | "classic" if !self.family.is_empty() => {
                Some(self.family.eq_ignore_ascii_case(tag))
            }
            "plunderstorm" | "wowhack" | "wowlabs" => Some(false),
            "standard" | "vanilla" | "tbc" | "wrath" | "cata" | "mists" | "camelot"
                if !self.game.is_empty() =>
            {
                Some(self.game.eq_ignore_ascii_case(tag))
            }
            _ => None,
        }
    }

    fn target(&self, raw: &str) -> (String, LoadStatus) {
        let mut path = raw.trim();
        let mut status = LoadStatus::Loaded;
        while let Some((prefix, tail)) = path
            .strip_suffix(']')
            .and_then(|value| value.rsplit_once('['))
        {
            if !prefix.ends_with(char::is_whitespace) && !prefix.ends_with(']') {
                break;
            }
            let (key, value) = tail
                .split_once(|c: char| c == ':' || c.is_whitespace())
                .unwrap_or((tail, ""));
            match self.condition(key, value.trim_start_matches(':')) {
                Some(false) => status = LoadStatus::Excluded,
                None if status != LoadStatus::Excluded => status = LoadStatus::Unresolved,
                _ => {}
            }
            path = prefix.trim_end();
        }
        let mut path = path.to_owned();
        for (placeholder, value) in [
            ("[Family]", &self.family),
            ("[Game]", &self.game),
            ("[TextLocale]", &self.text_locale),
            ("[RegionalTextLocale]", &self.text_locale),
            ("[AudioLocale]", &self.text_locale),
        ] {
            if path.contains(placeholder) && !value.is_empty() {
                path = path.replace(placeholder, value);
            }
        }
        if status == LoadStatus::Loaded && path.contains(['[', ']']) {
            status = LoadStatus::Unresolved;
        }
        (path, status)
    }
}

/// Outcome of an individual load edge, including duplicate attempts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LoadStatus {
    Loaded,
    Duplicate,
    Cycle,
    Missing,
    OptionalMissing,
    Excluded,
    Unresolved,
}

/// Original directive and its resolved target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LoadTrace {
    pub from: String,
    pub line: usize,
    pub requested: String,
    pub target: String,
    pub status: LoadStatus,
}

/// Action in the effective execution order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum LoadStep {
    Lua(String),
    Inline { path: String, script: usize },
}

/// Ordered files and inline code with a trace for every attempt.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LoadClosure {
    pub files: Vec<String>,
    pub steps: Vec<LoadStep>,
    pub trace: Vec<LoadTrace>,
    pub xml: BTreeMap<String, XmlDocument>,
}

/// Locate an include relative to its owner without leaving the indexed input root.
pub fn relative_path(owner: &str, requested: &str) -> Option<String> {
    if requested.starts_with(['/', '\\']) || requested.contains([':', '\0']) {
        return None;
    }
    let mut parts: Vec<_> = owner
        .rsplit_once('/')
        .map(|(dir, _)| dir.split('/').collect())
        .unwrap_or_default();
    for part in requested.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Resolve a manifest entry, preferring the including XML's directory when nested.
pub fn resolve_load_path(
    owner: &str,
    manifest: &str,
    requested: &str,
    exists: impl Fn(&str) -> bool,
) -> Option<String> {
    let local = relative_path(owner, requested);
    if owner == manifest || local.as_deref().is_some_and(&exists) {
        return local;
    }
    relative_path(manifest, requested)
        .filter(|path| exists(path))
        .or(local)
}

enum Work {
    Load(LoadTrace, String),
    Finish(String),
    Inline { path: String, script: usize },
}

/// Resolve TOC dependencies and XML includes with cycle and duplicate evidence.
pub fn load_closure(
    root: &str,
    documents: &BTreeMap<String, Document>,
    context: &LoadContext,
) -> LoadClosure {
    let paths: BTreeMap<_, _> = documents
        .keys()
        .map(|path| (path.to_ascii_lowercase(), path.as_str()))
        .collect();
    let mut manifests = BTreeMap::<String, Vec<&str>>::new();
    let depth = root.bytes().filter(|&b| b == b'/').count();
    let parent = root.rsplitn(3, '/').nth(2);
    for path in documents.keys().filter(|name| {
        name.to_ascii_lowercase().ends_with(".toc")
            && name.bytes().filter(|&b| b == b'/').count() == depth
            && name.rsplitn(3, '/').nth(2) == parent
    }) {
        let name = path.rsplit('/').nth(1).unwrap_or_else(|| {
            path.rsplit_once('.')
                .map_or(path.as_str(), |(stem, _)| stem)
        });
        manifests
            .entry(name.to_ascii_lowercase())
            .or_default()
            .push(path);
    }
    let mut result = LoadClosure::default();
    let (mut active, mut seen) = (BTreeSet::new(), BTreeSet::new());
    let mut work = vec![Work::Load(
        LoadTrace {
            from: String::new(),
            line: 1,
            requested: root.into(),
            target: root.into(),
            status: LoadStatus::Loaded,
        },
        root.into(),
    )];
    while let Some(item) = work.pop() {
        let (mut trace, manifest) = match item {
            Work::Finish(path) => {
                active.remove(&path);
                continue;
            }
            Work::Inline { path, script } => {
                result.steps.push(LoadStep::Inline { path, script });
                continue;
            }
            Work::Load(trace, manifest) => (trace, manifest),
        };
        let resolved = paths.get(&trace.target.to_ascii_lowercase()).copied();
        if trace.status == LoadStatus::Loaded {
            trace.status = match resolved {
                Some(path) if active.contains(path) => LoadStatus::Cycle,
                Some(path) if seen.contains(path) => LoadStatus::Duplicate,
                Some(_) => LoadStatus::Loaded,
                None => LoadStatus::Missing,
            };
        }
        if let Some(path) = resolved {
            trace.target = path.into();
        }
        let path = trace.target.clone();
        let toc = (trace.status == LoadStatus::Loaded
            && path.to_ascii_lowercase().ends_with(".toc"))
        .then(|| documents.get(&path).map(parse_toc))
        .flatten();
        if toc.as_ref().is_some_and(|toc| !context.allows_toc(toc)) {
            trace.status = LoadStatus::Excluded;
        }
        let status = trace.status;
        result.trace.push(trace);
        if status != LoadStatus::Loaded {
            continue;
        }
        let Some(document) = documents.get(&path) else {
            continue;
        };
        active.insert(path.clone());
        seen.insert(path.clone());
        result.files.push(path.clone());
        work.push(Work::Finish(path.clone()));
        let manifest = if path.to_ascii_lowercase().ends_with(".toc") {
            path.clone()
        } else {
            manifest
        };
        let edge = |load: &Load| {
            let (target, mut status) = context.target(&load.path);
            let target = resolve_load_path(&path, &manifest, &target, |p| {
                paths.contains_key(&p.to_ascii_lowercase())
            })
            .unwrap_or_else(|| {
                if status == LoadStatus::Loaded {
                    status = LoadStatus::Unresolved;
                }
                target
            });
            Work::Load(
                LoadTrace {
                    from: path.clone(),
                    line: load.line,
                    requested: load.path.clone(),
                    target,
                    status,
                },
                manifest.clone(),
            )
        };
        match path
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "toc" => {
                let Some(toc) = toc else { continue };
                work.extend(toc.loads.iter().rev().map(edge));
                for (deps, missing) in [
                    (&toc.optional_dependencies, LoadStatus::OptionalMissing),
                    (&toc.dependencies, LoadStatus::Missing),
                ] {
                    for dep in deps.iter().rev() {
                        let (name, mut status) = context.target(&dep.path);
                        let mut target = name.as_str();
                        if status == LoadStatus::Loaded {
                            match manifests.get(&name.to_ascii_lowercase()) {
                                Some(paths) => match choose_manifest(paths, &name, context) {
                                    Some(manifest) => target = manifest,
                                    None => status = LoadStatus::Unresolved,
                                },
                                None => status = missing,
                            }
                        };
                        work.push(Work::Load(
                            LoadTrace {
                                from: path.clone(),
                                line: dep.line,
                                requested: dep.path.clone(),
                                target: target.into(),
                                status,
                            },
                            target.into(),
                        ));
                    }
                }
            }
            "xml" => {
                let xml = parse_xml(document);
                work.extend(xml.order.iter().rev().map(|step| match *step {
                    XmlStep::Load(i) => edge(&xml.loads[i]),
                    XmlStep::Inline(script) => Work::Inline {
                        path: path.clone(),
                        script,
                    },
                }));
                result.xml.insert(path, xml);
            }
            "lua" => result.steps.push(LoadStep::Lua(path)),
            _ => {}
        }
    }
    result
}

fn choose_manifest<'a>(paths: &[&'a str], addon: &str, context: &LoadContext) -> Option<&'a str> {
    let mut tags: Vec<&str> = Vec::new();
    match context.game.to_ascii_lowercase().as_str() {
        "standard" => tags.extend(["Mainline", "Standard"]),
        "mists" => tags.extend(["Mists", "MOP"]),
        "vanilla" => tags.extend(["Vanilla", "Era", "Classic"]),
        "tbc" => tags.extend(["Anniversary", "TBC", "BCC"]),
        "wrath" => tags.extend(["Titan", "Wrath", "WOTLKC", "WOTLK"]),
        "camelot" => tags.extend(["Forever", "Camelot"]),
        _ => {
            if !context.game.is_empty() {
                tags.push(context.game.as_str());
            }
        }
    }
    for tag in &tags {
        for sep in ['_', '-'] {
            let candidate = format!("{addon}{sep}{tag}.toc");
            if let Some(found) = paths.iter().copied().find(|path| {
                path.rsplit('/')
                    .next()
                    .is_some_and(|leaf| leaf.eq_ignore_ascii_case(&candidate))
            }) {
                return Some(found);
            }
        }
    }
    let base = format!("{addon}.toc");
    if let Some(found) = paths.iter().copied().find(|path| {
        path.rsplit('/')
            .next()
            .is_some_and(|leaf| leaf.eq_ignore_ascii_case(&base))
    }) {
        return Some(found);
    }
    for sep in ['_', '-'] {
        let candidate = format!("{addon}{sep}{}.toc", context.family);
        if let Some(found) = paths.iter().copied().find(|path| {
            path.rsplit('/')
                .next()
                .is_some_and(|leaf| leaf.eq_ignore_ascii_case(&candidate))
        }) {
            return Some(found);
        }
    }
    if let [only] = paths {
        return Some(*only);
    }
    None
}
