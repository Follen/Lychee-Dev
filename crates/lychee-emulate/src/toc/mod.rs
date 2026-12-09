// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-toc/src/lib.rs, GPL-3.0-only).
mod metadata;
pub use metadata::TocMetadata;

use crate::RuntimeProfile;
use lychee_wow_lua::{
    encoding::Document,
    toc::{Load, LoadContext, LoadStatus, parse_toc},
};

#[derive(Clone, Debug)]
pub struct Manifest {
    pub metadata: TocMetadata,
    pub files: Vec<String>,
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
        let enabled = |key| matches!(get(key).to_ascii_lowercase().as_str(), "1" | "true");
        Self {
            files: resolve(&toc.loads),
            required: resolve(&toc.dependencies),
            optional: resolve(&toc.optional_dependencies),
            load_with: list("LoadWith"),
            saved_variables: list("SavedVariables"),
            character_variables: list("SavedVariablesPerCharacter"),
            allowed: context.allows_toc(&toc),
            enabled: !get("DefaultState").eq_ignore_ascii_case("disabled"),
            load_first: enabled("LoadFirst"),
            secure: enabled("UseSecureEnvironment"),
            on_demand: enabled("LoadOnDemand"),
            metadata,
        }
    }
}
