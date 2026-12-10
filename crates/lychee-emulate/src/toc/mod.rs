// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-toc/src/lib.rs, GPL-3.0-only).
mod metadata;
pub use metadata::TocMetadata;

use crate::RuntimeProfile;
use lychee_wow_lua::{
    encoding::Document,
    toc::{Load, LoadContext, LoadStatus, parse_toc},
};

#[derive(Clone, Debug)]
pub struct ManifestFile {
    pub path: String,
    pub secure: Option<bool>,
    pub global_only: bool,
    pub bootstrap: bool,
}
#[derive(Clone, Debug)]
pub struct Manifest {
    pub metadata: TocMetadata,
    pub files: Vec<ManifestFile>,
    pub required: Vec<String>,
    pub optional: Vec<String>,
    pub load_with: Vec<String>,
    pub saved_variables: Vec<String>,
    pub character_variables: Vec<String>,
    pub allowed: bool,
    pub enabled: bool,
    pub load_first: bool,
    pub secure: bool,
    pub on_demand: bool,
}

impl Manifest {
    pub fn parse(bytes: &[u8], profile: &RuntimeProfile) -> Self {
        let toc = parse_toc(&Document::new(bytes.to_vec()));
        let (family, game) = profile.source_family.load_context_family_game();
        let context = LoadContext {
            family: family.into(),
            game: game.into(),
            text_locale: profile.locale.clone(),
        };
        let resolve = |entries: &[Load]| {
            entries
                .iter()
                .filter_map(|e| {
                    let (path, status) = context.resolve_load(&e.path);
                    (status == LoadStatus::Loaded).then_some(path)
                })
                .collect()
        };
        let mut metadata = TocMetadata::default();
        for h in &toc.headers {
            match h.key.to_ascii_lowercase().as_str() {
                "dependencies"
                | "requireddeps"
                | "optionaldeps"
                | "loadwith"
                | "savedvariables"
                | "savedvariablespercharacter" => {
                    metadata.append_list_value(&h.key, h.value.clone())
                }
                _ => metadata.insert(&h.key, h.value.clone()),
            }
        }
        let get = |key| {
            metadata
                .get_ignore_ascii_case(key)
                .map_or("", String::as_str)
        };
        let list = |key| {
            get(key)
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        };
        let enabled = |key| {
            let (value, status) = context.resolve_load(get(key));
            status == LoadStatus::Loaded
                && matches!(value.to_ascii_lowercase().as_str(), "1" | "true")
        };
        Self {
            files: toc
                .loads
                .iter()
                .filter_map(|load| parse_file(&context, &load.path))
                .collect(),
            required: resolve(&toc.dependencies),
            optional: resolve(&toc.optional_dependencies),
            load_with: list("LoadWith"),
            saved_variables: list("SavedVariables"),
            character_variables: list("SavedVariablesPerCharacter"),
            allowed: context.allows_toc(&toc)
                && (!enabled("OnlyBetaAndPTR") || profile.product.is_none()),
            enabled: !get("DefaultState").eq_ignore_ascii_case("disabled"),
            load_first: enabled("LoadFirst"),
            secure: enabled("UseSecureEnvironment"),
            on_demand: enabled("LoadOnDemand"),
            metadata,
        }
    }
}

fn parse_file(context: &LoadContext, line: &str) -> Option<ManifestFile> {
    let mut remaining = line.trim_end();
    let mut predicates = Vec::new();
    let mut secure = None;
    let mut global_only = false;
    let mut bootstrap = false;
    while let Some((head, tag)) = remaining.strip_suffix(']').and_then(|s| s.rsplit_once('[')) {
        if !head.ends_with(char::is_whitespace) && !head.ends_with(']') {
            break;
        }
        let (key, value) = tag
            .trim()
            .split_once(|c: char| c == ':' || c.is_whitespace())
            .unwrap_or((tag, ""));
        let value = value.trim();
        if key.eq_ignore_ascii_case("Bootstrap") {
            bootstrap = true;
        } else if key.eq_ignore_ascii_case("LoadIntoEnvironment") {
            secure = Some(if value.eq_ignore_ascii_case("secure") {
                true
            } else if value.eq_ignore_ascii_case("global") {
                false
            } else {
                return None;
            });
        } else {
            global_only |= key.eq_ignore_ascii_case("AllowLoadEnvironment")
                && value.eq_ignore_ascii_case("global");
            predicates.push(tag);
        }
        remaining = head.trim_end();
    }
    let mut raw = remaining.to_owned();
    for predicate in predicates.into_iter().rev() {
        raw.push_str(" [");
        raw.push_str(predicate);
        raw.push(']');
    }
    let (path, status) = context.resolve_load(&raw);
    (status == LoadStatus::Loaded).then_some(ManifestFile {
        path,
        secure,
        global_only,
        bootstrap,
    })
}
