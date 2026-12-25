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
mod module_import;
pub(crate) mod modules;
mod secure_libraries;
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
    pub(crate) default_enabled: bool,
    pub(crate) saved_enabled: bool,
    status: Status,
    bootstrapped: bool,
}
#[derive(Default)]
pub struct AddonCatalog {
    entries: BTreeMap<String, Addon>,
    secure_libraries: BTreeSet<String>,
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
                let selected = selected.or(match (origin, paths.as_slice()) {
                    (SourceOrigin::Addon, [only]) => Some(only),
                    _ => None,
                });
                let Some(path) = selected else { continue };
                let bytes = source
                    .read_file_checked(origin, path)
                    .map_err(|e| runtime_error(format!("{path}: {e:?}")))?;
                let name = path.rsplit('/').nth(1).unwrap_or(&folder).to_string();
                let manifest = Manifest::parse(&bytes, profile);
                let default_enabled = manifest.enabled;
                let addon = Addon {
                    name: name.clone(),
                    origin,
                    path: path.clone(),
                    manifest,
                    default_enabled,
                    saved_enabled: default_enabled,
                    status: Status::Available,
                    bootstrapped: false,
                };
                if entries.insert(name.to_ascii_lowercase(), addon).is_some() {
                    return Err(runtime_error(format!("duplicate addon {name}")));
                }
            }
        }
        Ok(Self {
            entries,
            ..Self::default()
        })
    }
    pub(crate) fn add(&mut self, addon: Addon) -> LuaResult<()> {
        let key = addon.name.to_ascii_lowercase();
        if self.entries.contains_key(&key) {
            return Err(runtime_error(format!("duplicate addon {}", addon.name)));
        }
        self.entries.insert(key, addon);
        Ok(())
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
    pub(crate) fn set_enabled(&mut self, name: &str, enabled: bool) {
        if let Some(addon) = self.entries.get_mut(&name.to_ascii_lowercase()) {
            addon.manifest.enabled = enabled;
        }
    }
    pub(crate) fn set_all_enabled(&mut self, enabled: bool) {
        for addon in self.entries.values_mut() {
            if addon.origin == SourceOrigin::Addon {
                addon.manifest.enabled = enabled;
            }
        }
    }
    pub(crate) fn reset_addons(&mut self) {
        for addon in self.entries.values_mut() {
            if addon.origin == SourceOrigin::Addon {
                addon.manifest.enabled = addon.saved_enabled;
            }
        }
    }
    pub(crate) fn reset_disabled_addons(&mut self) {
        for addon in self.entries.values_mut() {
            if addon.origin == SourceOrigin::Addon {
                addon.manifest.enabled = addon.default_enabled;
            }
        }
    }
    pub(crate) fn save_addons(&mut self) {
        for addon in self.entries.values_mut() {
            addon.saved_enabled = addon.manifest.enabled;
        }
    }
    pub(crate) fn has_load_error(&self, name: &str) -> bool {
        self.get(name).is_some_and(|a| a.status == Status::Failed)
    }
    pub fn is_loaded(&self, name: &str) -> bool {
        self.get(name).is_some_and(|a| a.status == Status::Loaded)
    }
    pub fn eager(&self, mode: crate::BlizzardBootMode) -> Vec<String> {
        let mut addons: Vec<_> = self
            .entries
            .values()
            .filter(|a| a.manifest.allowed && a.manifest.enabled && !a.manifest.on_demand)
            .filter(|a| {
                a.origin == SourceOrigin::Addon
                    || match mode {
                        crate::BlizzardBootMode::FullGame => true,
                        crate::BlizzardBootMode::CoreClosure => {
                            crate::compat::is_core_addon(&a.name)
                        }
                        crate::BlizzardBootMode::OfflineMinimal => false,
                    }
            })
            .collect();
        addons.sort_by_key(|a| {
            (
                a.origin == SourceOrigin::Addon,
                !(a.manifest.load_first || a.manifest.secure),
            )
        });
        addons.into_iter().map(|a| a.name.clone()).collect()
    }
}

pub fn load(state: &mut LuaState, name: &str) -> LuaResult<()> {
    let key = name.to_ascii_lowercase();
    let addon = {
        let mut sim = sim_mut(state)?;
        let offline = sim.boot_mode == crate::BlizzardBootMode::OfflineMinimal;
        let addon = sim
            .addons
            .entries
            .get_mut(&key)
            .ok_or_else(|| runtime_error(format!("MISSING: {name}")))?;
        match addon.status {
            Status::Loaded | Status::Loading => return Ok(()),
            Status::Resolving => return Err(runtime_error(format!("dependency cycle at {name}"))),
            Status::Failed => return Err(runtime_error("addon load previously failed")),
            Status::Available => {}
        }
        if !addon.manifest.allowed
            || !addon.manifest.enabled
            || offline && addon.origin == SourceOrigin::Blizzard
        {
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
    // The addon's files have committed. Diagnostics from listeners or other
    // addons loaded in response must not change this addon's load receipt.
    if let Err(error) = crate::lua_api::frame::event(state, "ADDON_LOADED", &[value]) {
        sim_mut(state)?
            .lua_errors
            .push(format!("ADDON_LOADED {name}: {error}"));
    }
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
        if let Err(error) = load(state, &f) {
            sim_mut(state)?
                .lua_errors
                .push(format!("{f} LoadWith {name}: {error}"));
        }
    }
    Ok(())
}

pub(crate) fn addon_private(state: &mut LuaState, name: &str) -> Val {
    let tables = registry_table_or_create(state, "addon.private");
    let existing = table_get(state, tables, name);
    if !existing.is_nil() {
        return existing;
    }
    let private = create_table(state);
    table_set(state, tables, name, private);
    private
}

/// Bootstrap chunks publish the lazy entry points without loading the addon's payload.
pub(crate) fn bootstrap_on_demand(state: &mut LuaState) -> LuaResult<()> {
    let candidates = {
        let h = sim(state)?;
        h.addons
            .entries
            .values()
            .filter(|a| {
                a.status == Status::Available
                    && !a.bootstrapped
                    && a.manifest.on_demand
                    && a.manifest.allowed
                    && a.manifest.enabled
                    && a.manifest.files.iter().any(|f| f.bootstrap)
                    && (a.origin == SourceOrigin::Addon
                        || h.boot_mode == crate::BlizzardBootMode::FullGame)
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    for a in candidates {
        let private = addon_private(state, &a.name);
        let mut active = BTreeSet::new();
        for file in a.manifest.files.iter().filter(|f| f.bootstrap) {
            execute_manifest_file(state, &a, file, private, &mut active)
                .map_err(|e| runtime_error(format!("{} / {}: {e}", a.name, file.path)))?;
        }
        sim_mut(state)?
            .addons
            .entries
            .get_mut(&a.name.to_ascii_lowercase())
            .unwrap()
            .bootstrapped = true;
    }
    Ok(())
}

fn load_files(state: &mut LuaState, addon: &Addon) -> LuaResult<()> {
    // Shop TOCs omit their implicit FrameXML library prerequisite.
    if addon.origin == SourceOrigin::Blizzard
        && addon.name == "Blizzard_CatalogShopSharedTemplates"
        && sim(state)?.addons.get("Blizzard_SharedXML").is_some()
    {
        load(state, "Blizzard_SharedXML")?;
    }
    for dep in &addon.manifest.required {
        // Shipped eager Blizzard TOCs can form a strongly connected group. Its
        // ancestor is already scheduled by this traversal and will load on return.
        let pending_eager_dependency = {
            let s = sim(state)?;
            !s.started
                && addon.origin == SourceOrigin::Blizzard
                && !addon.manifest.on_demand
                && s.addons.get(dep).is_some_and(|other| {
                    other.origin == SourceOrigin::Blizzard
                        && !other.manifest.on_demand
                        && other.status == Status::Resolving
                })
        };
        if pending_eager_dependency {
            continue;
        }
        load(state, dep)
            .map_err(|e| runtime_error(format!("{} depends on {dep}: {e}", addon.name)))?;
    }
    for dep in &addon.manifest.optional {
        let eligible = sim(state)?.addons.get(dep).is_some_and(|d| {
            d.manifest.enabled
                && d.manifest.allowed
                && !matches!(d.status, Status::Resolving | Status::Loading)
        });
        if eligible {
            load(state, dep)
                .map_err(|e| runtime_error(format!("{} depends on {dep}: {e}", addon.name)))?;
        }
    }
    secure_libraries::prepare_dependencies(state, addon)?;
    sim_mut(state)?
        .addons
        .entries
        .get_mut(&addon.name.to_ascii_lowercase())
        .unwrap()
        .status = Status::Loading;
    let private = addon_private(state, &addon.name);
    let mut active = BTreeSet::new();
    for file in &addon.manifest.files {
        if file.bootstrap && addon.bootstrapped {
            continue;
        }
        let path = &file.path;
        execute_manifest_file(state, addon, file, private, &mut active).map_err(|e| {
            let mut context = String::new();
            if let lychee_lua_vm::LuaError::Runtime(err) = &e {
                use std::fmt::Write as _;
                for frame in err.traceback.iter().take(6) {
                    let _ = write!(&mut context, "\n  {}:{}", frame.source, frame.line);
                }
            }
            runtime_error(format!("{} / {path}: {e}{context}", addon.name))
        })?;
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
fn execute_manifest_file(
    state: &mut LuaState,
    addon: &Addon,
    file: &crate::toc::ManifestFile,
    private: Val,
    active: &mut BTreeSet<String>,
) -> LuaResult<()> {
    if let Some(secure) = file.secure
        && addon.origin == SourceOrigin::Blizzard
        && addon.manifest.secure != secure
    {
        let mut selected = addon.clone();
        selected.manifest.secure = secure;
        execute_file(state, &selected, &addon.path, &file.path, private, active)
    } else {
        execute_file(state, addon, &addon.path, &file.path, private, active)
    }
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
        execute_xml(state, addon, &canonical, text, private, active)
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
    let module = if sim(state)?.modules_enabled() {
        modules::begin(state, addon, path, &f)?
    } else {
        None
    };
    let value = call_function_state(state, chunk, &[name, private])?;
    if let Some(key) = module {
        modules::finish(state, key, value)?;
    }
    Ok(())
}

pub(crate) fn fragment(state: &mut LuaState, xml: &str) -> LuaResult<()> {
    let addon = Addon {
        name: "Fragment".into(),
        path: "Fragment/Fragment.toc".into(),
        origin: SourceOrigin::Addon,
        manifest: Manifest::parse(&[], &sim(state)?.profile),
        default_enabled: true,
        saved_enabled: true,
        status: Status::Loading,
        bootstrapped: false,
    };
    let private = addon_private(state, &addon.name);
    execute_xml(
        state,
        &addon,
        "Fragment/Fragment.xml",
        xml,
        private,
        &mut BTreeSet::new(),
    )
}

fn execute_xml(
    state: &mut LuaState,
    addon: &Addon,
    canonical: &str,
    text: &str,
    private: Val,
    active: &mut BTreeSet<String>,
) -> LuaResult<()> {
    let doc = xml_stream::prepared_document(text, &mut *sim_mut(state)?)
        .map_err(|e| runtime_error(format!("{canonical}: {e}")))?;
    for fragment in doc.iter() {
        let node = xml_stream::prepared_node(fragment, &mut *sim_mut(state)?)
            .map_err(|e| runtime_error(format!("{canonical}: {e}")))?;
        let el = &node.element;
        match el {
            crate::xml::XmlElement::Include(i) | crate::xml::XmlElement::IncludeLower(i) => {
                execute_file(state, addon, canonical, &i.file, private, active)?
            }
            crate::xml::XmlElement::Script(script)
            | crate::xml::XmlElement::ScriptLower(script) => {
                if let Some(path) = &script.file {
                    execute_file(state, addon, canonical, path, private, active)?;
                }
                if let Some(body) = &script.inline {
                    run_chunk(state, addon, canonical, body.as_bytes(), private)?;
                }
            }
            _ => template::element(state, el, addon, canonical, private)?,
        }
    }
    Ok(())
}
