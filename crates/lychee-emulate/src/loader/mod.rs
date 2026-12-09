// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/loader/mod.rs, GPL-3.0-only).
use crate::lua_api::{methods::*, sim, sim_mut};
use crate::{RuntimeProfile, SourceLayer, SourceOrigin, saved_vars::SavedVariables, toc::Manifest};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
use lychee_wow_lua::toc::resolve_load_path;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
pub mod bytecode;
pub mod template;
mod xml_stream;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Available,
    Resolving,
    Loading,
    Loaded,
    Failed,
}
#[derive(Clone)]
pub struct Addon {
    pub name: String,
    pub origin: SourceOrigin,
    pub path: String,
    pub manifest: Manifest,
    status: Status,
}
#[derive(Default)]
pub struct AddonCatalog {
    entries: BTreeMap<String, Addon>,
}
impl AddonCatalog {
    pub fn discover(source: &dyn SourceLayer, profile: &RuntimeProfile) -> LuaResult<Self> {
        let mut entries = BTreeMap::new();
        for origin in [SourceOrigin::Blizzard, SourceOrigin::Addon] {
            for folder in source.list_addon_dirs(origin) {
                let paths = source.list_addon_tocs(origin, &folder);
                let mut selected = None;
                for suffix in profile.source_family.toc_suffixes() {
                    let names = [
                        format!("{folder}{suffix}.toc"),
                        format!("{folder}{}.toc", suffix.replace('_', "-")),
                    ];
                    let mut matching = paths.iter().filter(|p| {
                        names
                            .iter()
                            .any(|n| p.rsplit('/').next().unwrap_or(p).eq_ignore_ascii_case(n))
                    });
                    if let Some(p) = matching.next() {
                        if matching.next().is_some() {
                            return Err(runtime_error(format!("ambiguous TOC for {folder}")));
                        }
                        selected = Some(p);
                        break;
                    }
                }
                let Some(path) = selected else { continue };
                let bytes = source
                    .read_file_checked(origin, path)
                    .map_err(|e| runtime_error(format!("{path}: {e:?}")))?;
                let name = path.rsplit('/').nth(1).unwrap_or(&folder).to_string();
                let addon = Addon {
                    name: name.clone(),
                    origin,
                    path: path.clone(),
                    manifest: Manifest::parse(&bytes, profile),
                    status: Status::Available,
                };
                if entries.insert(name.to_ascii_lowercase(), addon).is_some() {
                    return Err(runtime_error(format!("duplicate addon {name}")));
                }
            }
        }
        Ok(Self { entries })
    }
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &Addon> {
        self.entries.values()
    }
    pub(crate) fn loading(&self, name: &str) -> bool {
        self.get(name)
            .is_some_and(|a| matches!(a.status, Status::Resolving | Status::Loading))
    }
    pub fn get(&self, name: &str) -> Option<&Addon> {
        self.entries.get(&name.to_ascii_lowercase())
    }
    pub fn is_loaded(&self, name: &str) -> bool {
        self.get(name).is_some_and(|a| a.status == Status::Loaded)
    }
    pub fn eager(&self) -> Vec<String> {
        let mut addons: Vec<_> = self
            .entries
            .values()
            .filter(|a| a.manifest.allowed && a.manifest.enabled && !a.manifest.on_demand)
            .collect();
        addons.sort_by_key(|a| (!a.manifest.load_first, !a.manifest.secure));
        addons.into_iter().map(|a| a.name.clone()).collect()
    }
}

pub fn load(state: &mut LuaState, name: &str) -> LuaResult<()> {
    let key = name.to_ascii_lowercase();
    let addon = {
        let mut sim = sim_mut(state)?;
        let addon = sim
            .addons
            .entries
            .get_mut(&key)
            .ok_or_else(|| runtime_error(format!("MISSING: {name}")))?;
        match addon.status {
            Status::Loaded | Status::Loading => return Ok(()),
            Status::Resolving => return Err(runtime_error("dependency cycle")),
            Status::Failed => return Err(runtime_error("addon load previously failed")),
            Status::Available => {}
        }
        if !addon.manifest.allowed || !addon.manifest.enabled {
            return Err(runtime_error("DISABLED"));
        }
        addon.status = Status::Resolving;
        addon.clone()
    };
    let result = load_files(state, &addon);
    sim_mut(state)?.addons.entries.get_mut(&key).unwrap().status = if result.is_ok() {
        Status::Loaded
    } else {
        Status::Failed
    };
    result?;
    let value = create_string(state, &addon.name);
    crate::lua_api::frame::event(state, "ADDON_LOADED", &[value])?;
    let followers: Vec<_> = sim(state)?
        .addons
        .entries
        .values()
        .filter(|a| {
            a.status == Status::Available
                && a.manifest.allowed
                && a.manifest.enabled
                && a.manifest
                    .load_with
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(name))
        })
        .map(|a| a.name.clone())
        .collect();
    for f in followers {
        load(state, &f)?;
    }
    Ok(())
}

fn load_files(state: &mut LuaState, addon: &Addon) -> LuaResult<()> {
    for dep in &addon.manifest.required {
        load(state, dep)?;
    }
    for dep in &addon.manifest.optional {
        let eligible = sim(state)?.addons.get(dep).is_some_and(|d| {
            d.manifest.enabled
                && d.manifest.allowed
                && !matches!(d.status, Status::Resolving | Status::Loading)
        });
        if eligible {
            load(state, dep)?;
        }
    }
    sim_mut(state)?
        .addons
        .entries
        .get_mut(&addon.name.to_ascii_lowercase())
        .unwrap()
        .status = Status::Loading;
    let private = create_table(state);
    let tables = registry_table_or_create(state, "addon.private");
    table_set(state, tables, &addon.name, private);
    let mut active = BTreeSet::new();
    for path in &addon.manifest.files {
        execute_file(state, addon, &addon.path, path, private, &mut active)?;
    }
    for (character, names) in [
        (false, &addon.manifest.saved_variables),
        (true, &addon.manifest.character_variables),
    ] {
        let image = sim(state)?
            .saved_variables
            .image(&addon.name, character)
            .map(str::to_owned);
        if let Some(image) = image {
            SavedVariables::restore(state, &image, names)?;
        }
    }
    Ok(())
}
fn execute_file(
    state: &mut LuaState,
    addon: &Addon,
    owner: &str,
    requested: &str,
    private: Val,
    active: &mut BTreeSet<String>,
) -> LuaResult<()> {
    let source = Arc::clone(&sim(state)?.source);
    let path = resolve_load_path(owner, &addon.path, requested, |p| {
        source.resolve_case_insensitive(addon.origin, p).is_some()
    })
    .ok_or_else(|| runtime_error("invalid source path"))?;
    let canonical = source
        .resolve_case_insensitive(addon.origin, &path)
        .unwrap_or(path);
    let bytes = source
        .read_file_checked(addon.origin, &canonical)
        .map_err(|e| runtime_error(format!("{canonical}: {e:?}")))?;
    if active.len() >= 128 || !active.insert(canonical.clone()) {
        return Err(runtime_error(format!("recursive include {canonical}")));
    }
    let result = if canonical.to_ascii_lowercase().ends_with(".xml") {
        let text =
            std::str::from_utf8(&bytes).map_err(|_| runtime_error("invalid XML encoding"))?;
        let text = crate::xml::preprocess_xml(text.trim_start_matches('\u{feff}'))
            .map_err(|e| runtime_error(format!("{canonical}: {e}")))?;
        for range in
            xml_stream::elements(&text).map_err(|e| runtime_error(format!("{canonical}: {e}")))?
        {
            let fragment = xml_stream::expand(&text[range], &*sim(state)?)
                .map_err(|e| runtime_error(format!("{canonical}: {e}")))?;
            let el: crate::xml::XmlElement = quick_xml::de::from_str(&fragment)
                .map_err(|e| runtime_error(format!("{canonical}: {e}")))?;
            let el = &el;
            match el {
                crate::xml::XmlElement::Include(i) | crate::xml::XmlElement::IncludeLower(i) => {
                    execute_file(state, addon, &canonical, &i.file, private, active)?
                }
                crate::xml::XmlElement::Script(script)
                | crate::xml::XmlElement::ScriptLower(script) => {
                    if let Some(path) = &script.file {
                        execute_file(state, addon, &canonical, path, private, active)?;
                    }
                    if let Some(body) = &script.inline {
                        run_chunk(state, addon, &canonical, body.as_bytes(), private)?;
                    }
                }
                _ => template::element(state, el, addon, private)?,
            }
        }
        Ok(())
    } else if canonical.to_ascii_lowercase().ends_with(".lua") {
        run_chunk(state, addon, &canonical, &bytes, private)
    } else {
        Err(runtime_error(format!("unknown source type {canonical}")))
    };
    active.remove(&canonical);
    result
}
pub(crate) fn environment(state: &mut LuaState, addon: &Addon) -> Val {
    if addon.origin == SourceOrigin::Blizzard && addon.manifest.secure {
        registry_get(state, "addon.secure")
    } else {
        Val::Table(state.global)
    }
}
fn run_chunk(
    state: &mut LuaState,
    addon: &Addon,
    path: &str,
    bytes: &[u8],
    private: Val,
) -> LuaResult<()> {
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    let f = bytecode::compile(state, path, bytes)?;
    let chunk = Val::Function(f.gc_ref());
    let env = environment(state, addon);
    let set = registry_get(state, "engine.setfenv");
    call_function_state(state, set, &[chunk, env])?;
    lychee_lua_vm::stdlib::taint::set_closure_taint(
        state,
        f.gc_ref(),
        (addon.origin == SourceOrigin::Addon).then_some(addon.name.as_str()),
    )?;
    let name = create_string(state, &addon.name);
    call_function_state(state, chunk, &[name, private]).map(|_| ())
}
