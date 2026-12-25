use crate::{
    lua_api::{encoding::json_to_lua_value, frame},
    scene_emit::SceneTextureLookup,
    widget::{Frame, WidgetType},
    *,
};
use lychee_lua_vm::{CancelHandle, Lua, LuaApi, LuaApiMut, Val};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};
use thiserror::Error;
mod admin_actions;
mod sources;
use sources::DirectorySource;

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("lua runtime error: {0}")]
    Lua(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("toc error: {0}")]
    Toc(String),
    #[error("xml error: {0}")]
    Xml(String),
    #[error("invalid state: {0}")]
    InvalidState(String),
}

impl From<lychee_lua_vm::LuaError> for SessionError {
    fn from(err: lychee_lua_vm::LuaError) -> Self {
        Self::Lua(err.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SessionConfig {
    pub profile: RuntimeProfile,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub ui_scale: f32,
    pub instruction_budget: Option<u64>,
    pub deterministic_seed: u32,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            profile: RuntimeProfile::retail_default_zhcn(),
            viewport_width: 2560,
            viewport_height: 1440,
            ui_scale: 1.0,
            instruction_budget: Some(200_000_000),
            deterministic_seed: 0x5150_2026,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EventRecord {
    pub seq: u64,
    pub time_us: u64,
    pub event: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FrameSummary {
    pub frame_id: u64,
    pub name: Option<String>,
    pub widget_type: String,
    pub parent_id: Option<u64>,
    pub shown: bool,
    pub visible: bool,
    pub strata: String,
    pub frame_level: i32,
    pub clips_children: bool,
    pub rect: UiRect,
    pub scissor_rect: [i32; 4],
    pub text: Option<String>,
    pub value: Option<f32>,
    pub vertical_scroll: Option<f32>,
    pub mouse_enabled: bool,
    pub mouse_wheel_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SessionStatus {
    pub generation: u64,
    pub revision: u64,
    pub profile: RuntimeProfile,
    pub viewport: (u32, u32),
    pub ui_scale: f32,
    pub clock_us: u64,
    pub boot_mode: BlizzardBootMode,
    pub blizzard_addons_loaded: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot_mode_reason: Option<String>,
    pub frame_count: usize,
    pub loaded_addons: Vec<String>,
    pub focused_editbox: Option<u64>,
    pub hovered_frame: Option<u64>,
    pub lua_error_count: usize,
    pub world_hash: String,
    pub scene_hash: String,
    pub event_trace_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ApplyReceipt {
    pub generation: u64,
    pub revision: u64,
    pub world_hash: String,
    pub scene_hash: String,
    pub event_trace_hash: String,
    pub events_fired: usize,
    pub lua_errors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LoadedAddonReport {
    pub addon_name: String,
    pub toc_path: String,
    pub files_loaded: usize,
    pub lua_errors: Vec<String>,
}

pub use sources::resolve_logical_addon_name;

#[derive(Clone)]
enum InputSource {
    Directory(PathBuf, PathBuf),
    Fragment(String),
}

type SnapshotHits = ((u64, u64), Vec<HitRegion>);

pub struct EmulateSession {
    config: SessionConfig,
    env: WowLuaEnv,
    base: Arc<dyn SourceLayer>,
    inputs: Vec<InputSource>,
    roots: BTreeMap<String, PathBuf>,
    saved_variables_output: Option<PathBuf>,
    free_nameplates: Vec<u64>,
    world_seed_log: Vec<AdminAction>,
    snapshot_hits: RefCell<Option<SnapshotHits>>,
    generation: u64,
    revision: u64,
    requested_mode: BlizzardBootMode,
    catalog_override: Option<Arc<ApiCatalogOverlay>>,
}

impl EmulateSession {
    pub fn new(
        config: SessionConfig,
        data: Option<Arc<dyn DataProvider>>,
        text: Option<Rc<dyn TextMeasurer>>,
    ) -> Result<Self, SessionError> {
        Self::with_ports(
            config,
            Arc::new(DirectorySource::default()),
            data.unwrap_or_else(|| Arc::new(NullDataProvider)),
            text.unwrap_or_else(|| Rc::new(FallbackTextMeasurer)),
            Arc::new(FallbackIntlProvider),
            BlizzardBootMode::OfflineMinimal,
            BytecodeCachePolicy::Disabled,
        )
    }

    pub fn with_ports(
        config: SessionConfig,
        source: Arc<dyn SourceLayer>,
        data: Arc<dyn DataProvider>,
        text: Rc<dyn TextMeasurer>,
        intl: Arc<dyn IntlProvider>,
        mode: BlizzardBootMode,
        cache: BytecodeCachePolicy,
    ) -> Result<Self, SessionError> {
        let mut state = SimState::new(config.profile.clone(), source.clone(), data, text, intl)?;
        if state.boot_mode != BlizzardBootMode::OfflineMinimal {
            state.boot_mode = mode;
        }
        state.cache_policy = cache;
        let mut env = WowLuaEnv::new(state)?;
        if env.state.borrow().boot_mode == BlizzardBootMode::OfflineMinimal {
            env.lua.exec_bytes(
                include_bytes!(concat!(env!("OUT_DIR"), "/offline.luac")),
                "=(string)",
            )?;
        }
        env.lua.set_instruction_budget(config.instruction_budget);
        env.exec(&format!("math.randomseed({})", config.deterministic_seed))?;
        env.resize(UiSize {
            width: config.viewport_width.max(1) as f32,
            height: config.viewport_height.max(1) as f32,
        })?;
        let mut session = Self {
            roots: source.addon_roots(),
            config,
            env,
            base: source,
            catalog_override: None,
            saved_variables_output: None,
            free_nameplates: Vec::new(),
            world_seed_log: Vec::new(),
            snapshot_hits: RefCell::default(),
            inputs: Vec::new(),
            generation: 1,
            revision: 0,
            requested_mode: mode,
        };
        session.set_scale(session.config.ui_scale)?;
        Ok(session)
    }

    pub fn seed_bytecode(&mut self, pack: &crate::loader::bytecode::BytecodePack) {
        self.env.state.borrow_mut().seed_bytecode(pack);
    }

    pub fn seed_xml(&mut self, pack: crate::loader::bytecode::XmlPack) {
        self.env.state.borrow_mut().chunks.xml = pack;
    }

    /// The host validates and publishes each changed pack. Read-only sessions do no I/O.
    pub fn persist_compiled_packs(
        &mut self,
        write: impl Fn(&Path, &[u8]) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let mut state = self.env.state.borrow_mut();
        if let BytecodeCachePolicy::ReadWrite(path) = state.cache_policy.clone() {
            state.chunks.save_if_changed(|bytes| write(&path, bytes))?;
            state
                .chunks
                .xml
                .save_if_changed(|bytes| write(&path.with_extension("lxml"), bytes))?;
        }
        Ok(())
    }

    pub fn install_api_catalog(
        &mut self,
        catalog: Arc<ApiCatalogOverlay>,
    ) -> Result<(), SessionError> {
        use crate::lua_api::methods::{create_table, table_get, table_set};
        let state = self.env.lua.state_mut();
        for (key, groups) in [("Enum", &catalog.enums), ("Constants", &catalog.constants)] {
            let root = state.get_global_val(key);
            for (name, fields) in groups {
                let mut group = table_get(state, root, name);
                if group.is_nil() {
                    group = create_table(state);
                    table_set(state, root, name, group);
                }
                for (field, value) in fields {
                    let value = json_to_lua_value(state, value.clone());
                    table_set(state, group, field, value);
                }
            }
        }
        self.catalog_override = Some(catalog.clone());
        self.env.state.borrow_mut().catalog = catalog;
        let gaps = self.env.api_gaps();
        self.env.state.borrow_mut().coverage.documented_api_gaps = gaps;
        Ok(())
    }
    fn set_scale(&mut self, scale: f32) -> Result<(), SessionError> {
        if !scale.is_finite() || scale <= 0. {
            return Err(SessionError::InvalidState("invalid UI scale".into()));
        }
        self.config.ui_scale = scale;
        let mut s = self.env.state.borrow_mut();
        s.world.cvars.insert("uiScale".into(), scale.to_string());
        if let Some(id) = s.widgets.get_id_by_name("UIParent")
            && let Some(root) = s.widgets.get_mut(id)
        {
            root.scale = scale;
            s.widgets.sync_property_subtree(id);
            s.widgets.clear_all_layout_rects();
        }
        Ok(())
    }

    pub fn set_viewport(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        if self
            .env
            .resize(UiSize {
                width: width as f32,
                height: height as f32,
            })
            .is_ok()
        {
            self.config.viewport_width = width;
            self.config.viewport_height = height;
            self.revision += 1;
        }
    }

    fn cooldown_is_visually_active(f: &Frame, now: f64) -> bool {
        if f.cooldown_duration <= 0.0 || f.cooldown_paused {
            return false;
        }
        let mod_rate = if f.cooldown_mod_rate > 0.0 {
            f.cooldown_mod_rate
        } else {
            1.0
        };
        let real_duration = f.cooldown_duration / mod_rate;
        let bling_tail = if f.cooldown_draw_bling { 0.40 } else { 0.05 };
        let has_visual =
            f.cooldown_draw_swipe || !f.cooldown_hide_countdown || f.cooldown_draw_bling;
        has_visual
            && now >= f.cooldown_start
            && now <= f.cooldown_start + real_duration + bling_tail
    }

    pub fn offline_contract_overlaps(&self) -> Vec<String> {
        self.env
            .state
            .borrow()
            .offline_contract_overlaps
            .iter()
            .map(|(ns, name)| format!("{ns}.{name}"))
            .collect()
    }

    pub fn has_pending_tick(&self) -> bool {
        let s = self.env.state.borrow();
        let now = s.clock.seconds();
        s.ui_reload_requested
            || !s.events.is_empty()
            || s.pending_timers
            || s.gameplay.initialized().is_some_and(|gameplay| {
                gameplay
                    .timed_signal_maps
                    .values()
                    .any(|map| !map.signals.is_empty())
            })
            || s.animation_groups.values().any(|g| g.playing && !g.paused)
            || !s.active_on_update_ids().is_empty()
            || s.widgets.cooldown_ids().any(|id| {
                s.widgets.get(id).is_some_and(|f| {
                    Self::cooldown_is_visually_active(f, now) && s.widgets.is_ancestor_visible(id)
                })
            })
    }
    pub fn visual_epoch(&self) -> u64 {
        self.env.state.borrow().visual_epoch()
    }
    pub fn has_active_visible_cooldown(&self) -> bool {
        let s = self.env.state.borrow();
        let now = s.clock.seconds();
        s.widgets.cooldown_ids().any(|id| {
            s.widgets.get(id).is_some_and(|f| {
                Self::cooldown_is_visually_active(f, now) && s.widgets.is_ancestor_visible(id)
            })
        })
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn channel(&self) -> lychee_core::ChannelId {
        self.config.profile.channel
    }
    pub fn has_focused_editbox(&self) -> bool {
        input_dispatch::focused(&self.env.state.borrow()).is_some()
    }
    pub fn desired_cursor(&self) -> CursorShape {
        input_dispatch::desired_cursor(&self.env.state.borrow())
    }
    pub fn focused_editbox_selected_text(&self) -> Option<String> {
        let s = self.env.state.borrow();
        let f = s.widgets.get(input_dispatch::focused(&s)?)?;
        if f.editbox_password || f.editbox_secure_text || f.secret_text {
            return None;
        }
        let (a, b) = input_dispatch::keyboard::selection(f);
        let text = f.text.as_deref()?;
        (a < b).then(|| {
            text[layout::char_to_byte_index(text, a)..layout::char_to_byte_index(text, b)]
                .to_owned()
        })
    }
    fn clipboard_shortcut(&mut self, key: &str) -> Result<(), SessionError> {
        self.dispatch_input(HostInputEvent::KeyDown {
            key: key.into(),
            ctrl: true,
            shift: false,
            alt: false,
        })
    }
    pub fn cut_focused_editbox_selection(&mut self) -> Result<Option<String>, SessionError> {
        let selected = self.focused_editbox_selected_text();
        if selected.is_some() {
            self.clipboard_shortcut("X")?;
        }
        Ok(selected)
    }
    pub fn paste_into_focused_editbox(&mut self, text: &str) -> Result<bool, SessionError> {
        if !self.has_focused_editbox() {
            return Ok(false);
        }
        self.env.state.borrow_mut().clipboard.0 = text.into();
        self.clipboard_shortcut("V")?;
        Ok(true)
    }
    pub fn cancel_handle(&self) -> CancelHandle {
        self.env.lua.cancel_handle()
    }

    /// Import disk images for subsequent addon loads, without enabling disk writes.
    pub fn load_saved_variables_dir(&mut self, dir: &Path) -> std::io::Result<usize> {
        self.env
            .state
            .borrow_mut()
            .saved_variables
            .load_from_dir(dir)
    }

    /// Opt a persistent host into flushing its saved images on Lua UI reloads.
    pub fn set_saved_variables_output(&mut self, dir: PathBuf) {
        self.saved_variables_output = Some(dir);
    }

    /// Read live WTF files into this session for subsequent addon loads.
    pub fn load_saved_variables_wtf_readonly(
        &mut self,
        account_sv_dir: &Path,
        char_sv_dir: Option<&Path>,
    ) -> std::io::Result<usize> {
        self.env
            .state
            .borrow_mut()
            .saved_variables
            .load_from_wtf_readonly(account_sv_dir, char_sv_dir)
    }

    /// Capture declared addon globals and replace their disk images.
    pub fn save_saved_variables_dir(&mut self, dir: &Path) -> std::io::Result<usize> {
        self.env.capture_all_saved_variables().save_to_dir(dir)
    }

    /// Drain sound requests in playback order.
    pub fn take_pending_sounds(&mut self) -> Vec<SoundRequest> {
        std::mem::take(&mut self.env.state.borrow_mut().pending_sounds)
    }

    /// Snapshot all recorded sound triggers (both Lua `PlaySound*` and native `C_UnitAuras.AddAuraSound`).
    pub fn sound_log(&self) -> Vec<crate::RecordedSound> {
        self.env.state.borrow().sound_log.clone()
    }

    /// Drain cancellation requests, including handles already delivered to the audio host.
    pub fn take_stopped_sounds(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.env.state.borrow_mut().stopped_sounds)
    }

    /// Effective linear playback gain for a WoW sound channel.
    pub fn sound_gain(&self, channel: &str) -> f32 {
        let s = self.env.state.borrow();
        let cvar = |name: &str| s.cvars.get(&s.world, s.data_provider.as_ref(), name);
        if cvar("Sound_EnableAllSound").as_deref() == Some("0") {
            return 0.;
        }
        let volume = |name: &str| {
            cvar(name)
                .and_then(|v| v.parse::<f32>().ok())
                .filter(|v| v.is_finite())
                .unwrap_or(1.)
        };
        let channel_gain = match channel.to_ascii_lowercase().as_str() {
            "sfx" => volume("Sound_SFXVolume"),
            "music" => volume("Sound_MusicVolume"),
            "ambience" => volume("Sound_AmbienceVolume"),
            "dialog" => volume("Sound_DialogVolume"),
            _ => 1.,
        };
        (volume("Sound_MasterVolume") * channel_gain).clamp(0., 1.)
    }

    pub fn fstack_enabled(&self) -> bool {
        self.env.state.borrow().fstack_enabled
    }

    pub fn set_fstack(&mut self, enabled: bool) {
        self.env.state.borrow_mut().fstack_enabled = enabled;
    }

    pub fn toggle_fstack(&mut self) -> bool {
        let enabled = !self.fstack_enabled();
        self.set_fstack(enabled);
        enabled
    }

    pub fn load_addon_dir(
        &mut self,
        root: &Path,
        toc: Option<&Path>,
    ) -> Result<LoadedAddonReport, SessionError> {
        self.load_addon_dir_with_enabled(root, toc, None)
    }

    fn load_addon_dir_with_enabled(
        &mut self,
        root: &Path,
        toc: Option<&Path>,
        enabled_override: Option<bool>,
    ) -> Result<LoadedAddonReport, SessionError> {
        let (layer, path) = DirectorySource::mount(
            self.env.state.borrow().source.clone(),
            root,
            toc,
            &self.config.profile,
        )?;
        let catalog = loader::AddonCatalog::discover(&layer, &self.config.profile)?;
        let mut addon = catalog
            .get(&layer.name)
            .ok_or_else(|| SessionError::Toc("missing selected addon".into()))?
            .clone();
        if let Some(enabled) = enabled_override {
            addon.manifest.enabled = enabled;
        }
        let should_load = addon.manifest.enabled;
        let name = addon.name.clone();
        let count = addon.manifest.files.len();
        let start = {
            let mut s = self.env.state.borrow_mut();
            s.addons.add(addon)?;
            s.source = Arc::new(layer);
            s.lua_errors.len()
        };
        if should_load {
            self.env.lua.reset_instruction_count();
            self.env.load_addon(&name)?;
        }
        self.roots
            .insert(name.clone(), path.parent().unwrap().to_owned());
        self.inputs
            .push(InputSource::Directory(root.to_owned(), path.clone()));
        self.revision += 1;
        Ok(LoadedAddonReport {
            addon_name: name,
            toc_path: path.display().to_string(),
            files_loaded: if should_load { count } else { 0 },
            lua_errors: self.env.state.borrow().lua_errors[start..].to_vec(),
        })
    }
    pub fn load_xml_fragment(&mut self, xml: &str) -> Result<(), SessionError> {
        self.env.lua.reset_instruction_count();
        loader::fragment(self.env.lua.state_mut(), xml)?;
        self.inputs.push(InputSource::Fragment(xml.into()));
        self.revision += 1;
        Ok(())
    }
    pub fn fire_startup_events(&mut self) -> Result<(), SessionError> {
        self.env.lua.reset_instruction_count();
        self.env.boot()?;
        let gaps = self.env.api_gaps();
        self.env.state.borrow_mut().coverage.documented_api_gaps = gaps;
        self.revision += 1;
        Ok(())
    }
    /// Apply persistent initial world state before Blizzard UI and addons boot.
    ///
    /// Rejects runtime-only actions (such as `step_clock` or `eval_addon_lua`) and
    /// applies state mutations silently without firing premature runtime events.
    pub fn apply_initial_actions(&mut self, actions: &[AdminAction]) -> Result<(), SessionError> {
        for (idx, action) in actions.iter().enumerate() {
            if !action.is_initial_eligible() {
                return Err(SessionError::InvalidState(format!(
                    "initial[{idx}] action `{}` is runtime-only and cannot run before addon load",
                    action.op_name()
                )));
            }
        }
        for action in actions {
            self.apply_single_action(action, false)?;
            self.world_seed_log.push(action.clone());
        }
        self.revision += 1;
        Ok(())
    }

    fn apply_single_action(
        &mut self,
        action: &AdminAction,
        emit_events: bool,
    ) -> Result<(), SessionError> {
        match action {
            AdminAction::SetUnitHealth { unit, current, max } => {
                let max_changed = {
                    let mut guard = self.env.state.borrow_mut();
                    let entry =
                        guard
                            .world
                            .units
                            .entry(unit.clone())
                            .or_insert_with(|| UnitRecord {
                                guid: format!("Creature-0000-{unit}"),
                                name: unit.clone(),
                                class_file: "WARRIOR".to_owned(),
                                level: 80,
                                health: *current,
                                max_health: *max,
                                power: 0,
                                max_power: 0,
                                power_type: 0,
                            });
                    let prev_max = entry.max_health;
                    entry.health = *current;
                    entry.max_health = *max;
                    prev_max != *max
                };
                if emit_events {
                    self.fire_event("UNIT_HEALTH", &[serde_json::Value::String(unit.clone())])?;
                    if max_changed {
                        self.fire_event(
                            "UNIT_MAXHEALTH",
                            &[serde_json::Value::String(unit.clone())],
                        )?;
                    }
                }
            }
            AdminAction::SetUnitPower {
                unit,
                power_type,
                current,
                max,
            } => {
                let max_changed = {
                    let mut guard = self.env.state.borrow_mut();
                    let entry =
                        guard
                            .world
                            .units
                            .entry(unit.clone())
                            .or_insert_with(|| UnitRecord {
                                guid: format!("Creature-0000-{unit}"),
                                name: unit.clone(),
                                class_file: "MAGE".to_owned(),
                                level: 80,
                                health: 100,
                                max_health: 100,
                                power: *current,
                                max_power: *max,
                                power_type: *power_type,
                            });
                    let prev_max = entry.max_power;
                    entry.power_type = *power_type;
                    entry.power = *current;
                    entry.max_power = *max;
                    prev_max != *max
                };
                if emit_events {
                    self.fire_event(
                        "UNIT_POWER_UPDATE",
                        &[serde_json::Value::String(unit.clone())],
                    )?;
                    if max_changed {
                        self.fire_event(
                            "UNIT_MAXPOWER",
                            &[serde_json::Value::String(unit.clone())],
                        )?;
                    }
                }
            }
            AdminAction::SetCombat { in_combat } => {
                let prev = {
                    let mut guard = self.env.state.borrow_mut();
                    let p = guard.world.in_combat;
                    guard.world.in_combat = *in_combat;
                    p
                };
                if emit_events && prev != *in_combat {
                    let ev = if *in_combat {
                        "PLAYER_REGEN_DISABLED"
                    } else {
                        "PLAYER_REGEN_ENABLED"
                    };
                    self.fire_event(ev, &[])?;
                }
            }
            AdminAction::CombatLogEvent {
                subevent,
                source_guid,
                source_name,
                dest_guid,
                dest_name,
                spell_id,
                spell_name,
                amount,
                critical,
            } => {
                self.fire_combat_log(
                    subevent,
                    (source_guid, source_name),
                    (dest_guid, dest_name),
                    (*spell_id, spell_name),
                    *amount,
                    *critical,
                )?;
            }
            AdminAction::SimulateCombatTick { step } => self.simulate_combat_tick(*step)?,
            AdminAction::SetTarget { unit_guid } => {
                self.env.state.borrow_mut().world.target_guid = unit_guid.clone();
                if emit_events {
                    self.fire_event("PLAYER_TARGET_CHANGED", &[])?;
                }
            }
            AdminAction::ApplyAura {
                unit,
                spell_id,
                name,
                applications,
                duration_sec,
                is_helpful,
                secret_fields,
            } => {
                let (aura_id, was_added) = {
                    let mut guard = self.env.state.borrow_mut();
                    let now_sec = guard.clock.seconds();
                    let existing = guard.world.auras.get_mut(unit).and_then(|list| {
                        list.iter_mut()
                            .find(|a| a.spell_id == *spell_id && *applications > a.applications)
                    });
                    if let Some(record) = existing {
                        let aid = record.aura_instance_id;
                        record.name.clone_from(name);
                        record.applications = *applications;
                        record.duration_sec = *duration_sec;
                        record.expiration_time_sec = now_sec + *duration_sec;
                        record.is_helpful = *is_helpful;
                        record.secret_fields.clone_from(secret_fields);
                        if emit_events {
                            crate::c_api::unit_auras::aura_sound::fire_matching(
                                &mut guard,
                                crate::c_api::unit_auras::aura_sound::AuraSoundTrigger::ApplicationsIncreased,
                                unit,
                                *spell_id,
                            );
                        }
                        (aid, false)
                    } else {
                        let aid = guard.world.next_aura_instance_id;
                        guard.world.next_aura_instance_id += 1;
                        guard
                            .world
                            .auras
                            .entry(unit.clone())
                            .or_default()
                            .push(AuraRecord {
                                aura_instance_id: aid,
                                spell_id: *spell_id,
                                name: name.clone(),
                                applications: *applications,
                                duration_sec: *duration_sec,
                                expiration_time_sec: now_sec + *duration_sec,
                                is_helpful: *is_helpful,
                                secret_fields: secret_fields.clone(),
                            });
                        if emit_events {
                            crate::c_api::unit_auras::aura_sound::fire_matching(
                                &mut guard,
                                crate::c_api::unit_auras::aura_sound::AuraSoundTrigger::Added,
                                unit,
                                *spell_id,
                            );
                        }
                        (aid, true)
                    }
                };
                if emit_events {
                    let payload = if was_added {
                        serde_json::json!({ "addedAuras": [{ "auraInstanceID": aura_id }] })
                    } else {
                        serde_json::json!({ "updatedAuraInstanceIDs": [aura_id] })
                    };
                    self.fire_event(
                        "UNIT_AURA",
                        &[serde_json::Value::String(unit.clone()), payload],
                    )?;
                }
            }
            AdminAction::StepClock { delta_us } => {
                self.step_clock(*delta_us)?;
            }
            AdminAction::StepFrames { frames } => {
                self.step_frames(*frames)?;
            }
            AdminAction::DispatchInput { input } => {
                self.dispatch_input(input.clone())?;
            }
            AdminAction::FireEvent { name, args } => {
                self.fire_event(name, args)?;
            }
            AdminAction::EvalAddonLua { code } => {
                let _ = self.eval_addon_lua(code)?;
            }
            AdminAction::SetCVar { name, value } => {
                if name.eq_ignore_ascii_case("uiScale")
                    && let Ok(scale) = value.parse()
                {
                    self.set_scale(scale)?;
                }
                {
                    let mut s = self.env.state.borrow_mut();
                    let SimState { cvars, world, .. } = &mut *s;
                    cvars.set(world, name, value.clone());
                }
                if emit_events {
                    self.fire_event("CVAR_UPDATE", &[name.clone().into(), value.clone().into()])?;
                    if name.eq_ignore_ascii_case("uiScale") {
                        self.fire_event("UI_SCALE_CHANGED", &[])?;
                    }
                }
            }
            AdminAction::StubApi { .. } | AdminAction::ClearApiStub { .. } => {
                self.env.apply_stub(action.clone())?
            }
            AdminAction::Slash { command, args } => {
                self.run_slash_command(command, args)?;
            }
            action => self.apply_gameplay_action(action, emit_events)?,
        }
        Ok(())
    }

    pub fn apply_actions(&mut self, actions: &[AdminAction]) -> Result<ApplyReceipt, SessionError> {
        let mut trace_start = self.env.state.borrow().event_trace.len();
        let mut err_start = self.env.state.borrow().lua_errors.len();
        for action in actions {
            self.apply_single_action(action, true)?;
            if action.is_initial_eligible() {
                self.world_seed_log.push(action.clone());
            }
            if self.service_ui_reload()? {
                trace_start = 0;
                err_start = 0;
            }
        }
        if self.service_ui_reload()? {
            trace_start = 0;
            err_start = 0;
        }
        self.revision += 1;
        let status = self.status();
        let s = self.env.state.borrow();
        let events_fired = s.event_trace.len().saturating_sub(trace_start);
        let lua_errors = s.lua_errors.get(err_start..).unwrap_or_default().to_vec();
        Ok(ApplyReceipt {
            generation: self.generation,
            revision: self.revision,
            world_hash: status.world_hash,
            scene_hash: status.scene_hash,
            event_trace_hash: status.event_trace_hash,
            events_fired,
            lua_errors,
        })
    }
    fn fire_combat_log(
        &mut self,
        subevent: &str,
        source: (&str, &str),
        dest: (&str, &str),
        spell: (u32, &str),
        amount: i64,
        critical: bool,
    ) -> Result<(), SessionError> {
        let now = self.env.state.borrow().clock.seconds();
        self.env.state.borrow_mut().combat_log_event = vec![
            now.into(),
            subevent.into(),
            false.into(),
            source.0.into(),
            source.1.into(),
            0x511.into(),
            0.into(),
            dest.0.into(),
            dest.1.into(),
            0x10a48.into(),
            0.into(),
            spell.0.into(),
            spell.1.into(),
            1.into(),
            amount.into(),
            (-1).into(),
            1.into(),
            0.into(),
            0.into(),
            0.into(),
            critical.into(),
        ];
        let result = self.fire_event("COMBAT_LOG_EVENT_UNFILTERED", &[]);
        self.env.state.borrow_mut().combat_log_event.clear();
        result
    }

    fn simulate_combat_tick(&mut self, step: u32) -> Result<(), SessionError> {
        let mut sim = self.env.state.borrow_mut();
        let now = sim.clock.seconds();
        let world = &mut sim.world;
        let entered_combat = !std::mem::replace(&mut world.in_combat, true);
        // A triangular wave advances in equal increments even when the step counter wraps.
        let wave = i64::from((step % 32).abs_diff(16));
        let source = world.tick_demo_unit("player", wave, now);
        let dest = world.tick_demo_unit("target", 16 - wave, now);
        let target_changed = world.target_guid.as_ref() != Some(&dest.0);
        world.target_guid = Some(dest.0.clone());
        drop(sim);
        if entered_combat {
            self.fire_event("PLAYER_REGEN_DISABLED", &[])?;
        }
        if target_changed {
            self.fire_event("PLAYER_TARGET_CHANGED", &[])?;
        }
        for unit in ["player", "target"] {
            self.fire_event("UNIT_HEALTH", &[unit.into()])?;
            self.fire_event("UNIT_POWER_UPDATE", &[unit.into(), "MANA".into()])?;
            self.fire_event(
                "UNIT_AURA",
                &[unit.into(), serde_json::json!({"isFullUpdate": true})],
            )?;
        }
        self.fire_combat_log(
            "SPELL_DAMAGE",
            (&source.0, &source.1),
            (&dest.0, &dest.1),
            (133, "Fireball"),
            40 + wave * 3,
            step.is_multiple_of(5),
        )
    }

    fn resolve_pending_layout(&self) {
        let mut s = self.env.state.borrow_mut();
        if s.widgets.has_pending_layout_work() {
            scene_emit::resolve_layout(&mut s);
        }
    }
    pub fn fire_event(
        &mut self,
        name: &str,
        args: &[serde_json::Value],
    ) -> Result<(), SessionError> {
        self.env.lua.reset_instruction_count();
        let state = self.env.lua.state_mut();
        let args = args
            .iter()
            .cloned()
            .map(|value| json_to_lua_value(state, value))
            .collect::<Vec<_>>();
        frame::event(state, name, &args)?;
        self.resolve_pending_layout();
        self.revision += 1;
        Ok(())
    }
    pub fn step_clock(&mut self, delta: u64) -> Result<(), SessionError> {
        self.env.lua.reset_instruction_count();
        self.env.advance_us(delta)?;
        self.revision += 1;
        Ok(())
    }
    pub fn step_frames(&mut self, frames: u32) -> Result<(), SessionError> {
        let step = self.env.state.borrow().clock.frame_step_us;
        for _ in 0..frames {
            self.step_clock(step)?;
        }
        Ok(())
    }
    pub fn dispatch_input_with_clipboard(
        &mut self,
        input: &HostInputEvent,
        clipboard: &mut dyn input_dispatch::ClipboardPort,
    ) -> input_dispatch::InputDispatchResult {
        self.env.lua.reset_instruction_count();
        let result = self.env.dispatch_input_with_clipboard(input, clipboard);
        self.resolve_pending_layout();
        if result.dirty {
            self.revision += 1;
        }
        result
    }
    pub fn dispatch_input(&mut self, input: HostInputEvent) -> Result<(), SessionError> {
        self.env.lua.reset_instruction_count();
        self.env.dispatch_input(&input)?;
        self.resolve_pending_layout();
        self.revision += 1;
        Ok(())
    }
    pub fn run_slash_command(&mut self, command: &str, args: &str) -> Result<bool, SessionError> {
        self.env.lua.reset_instruction_count();
        let command = command.trim();
        let mut handled = self.env.dispatch_slash(&format!("{command} {args}"))?;
        if !handled
            && (command.eq_ignore_ascii_case("/fstack")
                || command.eq_ignore_ascii_case("/framestack"))
        {
            self.toggle_fstack();
            handled = true;
        }
        crate::c_api::timer::advance(self.env.lua.state_mut())?;
        self.resolve_pending_layout();
        self.revision += 1;
        Ok(handled)
    }
    fn compile_eval(&mut self, code: &str) -> Result<lychee_lua_vm::Function, SessionError> {
        let lua = &mut self.env.lua;
        Ok(lua
            .load_bytes(format!("return {code}").as_bytes(), "=(eval)")
            .or_else(|_| lua.load_bytes(code.as_bytes(), "=(eval)"))?)
    }
    pub fn check_lua_syntax(&mut self, code: &str) -> Result<(), SessionError> {
        self.compile_eval(code).map(drop)
    }
    pub fn eval_addon_lua(&mut self, code: &str) -> Result<String, SessionError> {
        self.env.lua.reset_instruction_count();
        let f = self.compile_eval(code)?;
        let vals = self.env.lua.call_function_traced(&f, &[])?;
        let result = format_lua_vals(&self.env.lua, &vals);
        crate::c_api::timer::advance(self.env.lua.state_mut())?;
        self.resolve_pending_layout();
        self.revision += 1;
        Ok(result)
    }

    /// Inspect a widget returned by an addon expression, including anonymous child frames.
    pub fn frame_by_lua_expression(&mut self, expr: &str) -> Result<FrameSummary, SessionError> {
        self.env.lua.reset_instruction_count();
        let f = self
            .env
            .lua
            .load_bytes(format!("return {expr}").as_bytes(), "=(frame query)")?;
        let vals = self.env.lua.call_function_traced(&f, &[])?;
        let id = frame::id(
            self.env.lua.state(),
            vals.first().copied().unwrap_or(Val::Nil),
        )?;
        self.frame_by_id_or_name(&id.to_string())
            .ok_or_else(|| SessionError::InvalidState("unknown frame".into()))
    }
    pub fn probe_restricted_lua(&mut self, code: &str) -> Result<String, SessionError> {
        use crate::bridge::{FromStack, IntoStack};
        use crate::lua_api::globals::bindings::{normalize_chord, resolve_binding};
        use serde_json::json;
        // The probe runs in a separate VM with a read-only copy of world state.
        let mut lua = Lua::new_with(
            lychee_lua_vm::StdLib::BASE
                | lychee_lua_vm::StdLib::MATH
                | lychee_lua_vm::StdLib::STRING
                | lychee_lua_vm::StdLib::TABLE,
        )?;
        for global in [
            "loadfile",
            "dofile",
            "load",
            "loadstring",
            "collectgarbage",
            "getfenv",
            "setfenv",
            "print",
        ] {
            lua.set_global_val(global, Val::Nil)?;
        }
        lua.set_instruction_budget(self.config.instruction_budget);
        let mut snapshot = serde_json::to_value(self.world_state())
            .map_err(|e| SessionError::InvalidState(e.to_string()))?;
        let s = self.env.state.borrow();
        let game = &s.gameplay;
        let group = &game.group;
        let overrides: BTreeMap<_, _> = game
            .override_bindings
            .iter()
            .filter_map(|b| Some((b.key.clone(), resolve_binding(&s, &b.key)?)))
            .collect();
        let fields = json!({
            "api_stubs": s.stubs.rules,
            "clock_sec": s.clock.seconds(), "generation": self.generation, "revision": self.revision,
            "viewport": {"width": self.config.viewport_width, "height": self.config.viewport_height},
            "ui_scale": self.config.ui_scale, "money": game.inventory.money,
            "specialization_index": game.specialization_index, "encounter_active": s.encounter_active,
            "challenge_active": s.challenge_active, "is_raid": group.raid, "group_roles": group.roles,
            "instance_name": game.instance.as_ref().map(|i| &i.name),
            "cast": game.cast, "channel": game.channel, "unit_casts": game.unit_casts, "unit_channels": game.unit_channels,
            "nameplates": s.nameplates.keys().collect::<Vec<_>>(), "bindings": game.bindings, "override_bindings": overrides,
            "pending_sounds_count": s.pending_sounds.len(), "lua_errors_count": s.lua_errors.len(),
            "sounds": s.sound_log,
            "aura_sounds_count": s.gameplay.aura_sounds.registrations.len(),
            "aura_sounds": s.gameplay.aura_sounds.registrations,
            "frame_count": s.widgets.iter_ids().count(), "fstack_enabled": s.fstack_enabled,
        });
        let extra_fields = json!({
            "movement": game.movement,
            "shapeshift_form": game.shapes.forms.iter().position(|f| f.is_active).map_or(0, |i| i + 1),
            "known_spells_count": game.known_spells.len(),
            "spell_cooldowns": game.spell_cooldowns,
            "spell_charges": game.spell_charges,
            "quest_count": game.quest_log.entries.len(),
            "reputation_count": game.reputation.factions.len(),
            "major_factions_count": game.renown.rows.len(),
            "active_interactions": game.active_player_interactions,
            "guild_name": game.guild.name,
            "macros_count": game.macros.len(),
            "achievements_earned_count": game.achievements.earned.len(),
            "weekly_activities_count": game.weekly.activities.len(),
            "maw_buffs": game.maw_buffs,
            "dueler": game.dueler,
            "incoming_resurrections": game.incoming_resurrections,
            "predicted_cast_cost": game.predicted_cast_cost,
            "masked_names_enabled": game.masked_names_enabled,
            "self_found_units": game.self_found_units,
            "forever_experience_preset": game.forever_experience_preset,
            "mounts_count": game.systems.mounts.len(),
            "usable_toys_count": game.usable_toys.len(),
            "transmog_favorites_count": game.systems.favorite_transmog_appearances.len(),
            "trait_committed_ranks_count": game.talents.committed_ranks.len(),
            "completed_quests_count": game.quest_log.completed_quests.len(),
            "auction_bids_count": game.auction_bids.len(),
            "auction_replicate_count": game.auction_replicate_items.len(),
            "loot_rolls_count": game.loot_rolls.len(),
            "lfg_search_results_count": game.group_finder.search_results.len(),
            "guild_members_count": game.guild.members.len(),
            "gossip_open": game.systems.gossip_open,
            "trade_skill_open": game.economy.trade_skill_open,
            "offline_domain_count": game.offline_domain.len(),
        });
        if let Some(target) = snapshot.as_object_mut() {
            if let serde_json::Value::Object(map) = fields {
                target.extend(map);
            }
            if let serde_json::Value::Object(map) = extra_fields {
                target.extend(map);
            }
        }

        // Only immutable lookup inputs cross into the probe VM. Provider-only CVar
        // defaults can then be resolved by name without borrowing the addon VM.
        struct ProbeCVars(crate::cvars::CVarStorage, Arc<dyn DataProvider>);
        let mut effective = crate::cvars::CVarStorage::default();
        for name in s
            .cvars
            .names(&s.world)
            .iter()
            .chain(s.cvars.temporary.keys())
        {
            if let Some(value) = s.cvars.get(&s.world, s.data_provider.as_ref(), name) {
                effective.register(name, &value);
            }
        }
        lua.state_mut()
            .set_app_data(ProbeCVars(effective, s.data_provider.clone()));
        drop(s);
        lua.register_function("GetCVar", |state| {
            let name = String::from_stack(state, 1)?;
            let value = state
                .app_data::<ProbeCVars>()
                .and_then(|c| c.0.default_value(c.1.as_ref(), &name));
            value.into_stack(state)
        })?;
        lua.register_function("__normalize_chord", |s| {
            normalize_chord(&String::from_stack(s, 1)?).into_stack(s)
        })?;
        let classes = json_to_lua_value(
            lua.state_mut(),
            json!(crate::c_api::specialization::CLASS_FILES),
        );
        lua.set_global_val("__class_files", classes)?;
        let world = json_to_lua_value(lua.state_mut(), snapshot);
        lua.set_global_val("A_Admin", world)?;
        if let Val::Table(root) = world {
            // The JSON snapshot forms a tree. Protect each table, including arrays
            // reached through the Lua table library, while keeping normal GC tracing.
            let mut pending = vec![root];
            while let Some(id) = pending.pop() {
                let Some(table) = lua.state_mut().gc.tables.get_mut(id) else {
                    continue;
                };
                table.make_read_only();
                let values = table
                    .array_slice()
                    .iter()
                    .copied()
                    .chain(table.hash_entries().into_iter().map(|(_, v)| v));
                pending.extend(
                    values.filter_map(|v| if let Val::Table(t) = v { Some(t) } else { None }),
                );
            }
        }
        lua.exec(r#"
            local a, classes, normalize = A_Admin, __class_files, __normalize_chord
            __class_files, __normalize_chord = nil, nil
            local function unit(token)
                if a.units[token] then return a.units[token] end
                local guid = (token == "target" and a.target_guid)
                    or (token == "focus" and a.focus_guid)
                    or (token == "mouseover" and a.mouseover_guid)
                if guid then
                    for _, u in pairs(a.units) do if u.guid == guid then return u end end
                end
            end
            for name, field in pairs({UnitHealth="health", UnitHealthMax="max_health",
                    UnitPower="power", UnitPowerMax="max_power", UnitName="name", UnitLevel="level"}) do
                _G[name] = function(token) local u = unit(token); return u and u[field] end
            end
            function UnitClass(token)
                local u = unit(token)
                if u then
                    for id, class in ipairs(classes) do if class == u.class_file then return class, class, id end end
                    return u.class_file, u.class_file, nil
                end
            end
            function InCombatLockdown() return a.in_combat end
            function GetMoney() return a.money end
            function GetZoneText() return a.zone_name end
            function GetSubZoneText() return a.subzone_name end
            function GetSpecialization() return a.specialization_index end
            function IsInGroup() return next(a.group_roles) ~= nil end
            function IsInRaid() return a.is_raid end
            function GetNumGroupMembers()
                local n = 0
                for _ in pairs(a.group_roles) do n = n + 1 end
                return n
            end
            function GetBindingAction(key, include_overrides)
                key = normalize(key)
                return (include_overrides and a.override_bindings[key]) or a.bindings[key] or ""
            end
        "#)?;
        let state = lua.state_mut();
        if let Some(globals) = state.gc.tables.get_mut(state.global) {
            globals.make_read_only();
        }
        let f = lua.load_bytes(format!("return {code}").as_bytes(), "=(probe)")?;
        let vals = lua.call_function_traced(&f, &[])?;
        Ok(format_lua_vals(&lua, &vals))
    }
    pub fn ui_reload_requested(&self) -> bool {
        self.env.state.borrow().ui_reload_requested
    }

    pub fn service_ui_reload(&mut self) -> Result<bool, SessionError> {
        if !self.ui_reload_requested() {
            return Ok(false);
        }
        self.env.state.borrow_mut().ui_reload_requested = false;
        let _ = self.fire_event("PLAYER_LOGOUT", &[]);
        let saved_variables = self.env.capture_all_saved_variables();
        if let Some(dir) = &self.saved_variables_output {
            saved_variables.save_to_dir(dir)?;
        }
        let enabled_overrides = self.env.addon_enabled_overrides();
        let next =
            self.build_reload_candidate_with_state(saved_variables, &enabled_overrides, false)?;
        *self = next;
        Ok(true)
    }

    pub fn build_reload_candidate(&mut self) -> Result<Self, SessionError> {
        let saved_variables = self.env.capture_all_saved_variables();
        let enabled_overrides = self.env.addon_enabled_overrides();
        self.build_reload_candidate_with_state(saved_variables, &enabled_overrides, true)
    }

    fn build_reload_candidate_with_state(
        &self,
        saved_variables: crate::saved_vars::SavedVariables,
        enabled_overrides: &BTreeMap<String, bool>,
        reject_startup_lua_errors: bool,
    ) -> Result<Self, SessionError> {
        let source = self
            .base
            .refreshed()
            .map_err(SessionError::InvalidState)?
            .unwrap_or_else(|| self.base.clone());
        let s = self.env.state.borrow();
        let mut next = Self::with_ports(
            self.config.clone(),
            source,
            s.data_provider
                .refresh_for_reload()
                .unwrap_or_else(|| s.data_provider.clone()),
            s.text_measurer.clone(),
            s.intl_provider.clone(),
            self.requested_mode,
            s.cache_policy.clone(),
        )?;
        let (
            saved_world,
            saved_clock,
            saved_bags,
            saved_equipment,
            saved_overlays,
            saved_challenge,
            saved_encounter,
            saved_pet_battle,
            saved_unit_maps,
            saved_unit_positions,
            saved_hardcore,
        ) = {
            let mut next_state = next.env.state.borrow_mut();
            next_state.seed_bytecode(&s.chunks);
            next_state.saved_variables = saved_variables;
            next_state.fstack_enabled = s.fstack_enabled;
            for (name, &enabled) in enabled_overrides {
                next_state.addons.set_enabled(name, enabled);
            }
            (
                s.world.clone(),
                s.clock,
                s.bags.clone(),
                s.equipment.clone(),
                s.spell_overlays.clone(),
                s.challenge_active,
                s.encounter_active,
                s.pet_battle,
                s.unit_maps.clone(),
                s.unit_map_positions.clone(),
                s.hardcore_realm,
            )
        };
        let saved_gameplay = s.gameplay.initialized().map(|g| {
            (
                g.offline_domain.clone(),
                g.talents.committed_ranks.clone(),
                g.talents.committed_selections.clone(),
                g.talents.currency_balances.clone(),
                g.talents.node_max_ranks.clone(),
                g.talents.configs.clone(),
                g.talents.active_config_id,
                g.auction_owned.clone(),
                g.auction_bids.clone(),
                g.auction_browse_results.clone(),
                g.auction_favorites.clone(),
                g.auction_replicate_items.clone(),
                g.quest_log.clone(),
                g.known_spells.clone(),
                g.spellbook_entries.clone(),
                g.spellbook_overrides.clone(),
                g.spell_cooldowns.clone(),
                g.spell_charges.clone(),
                g.cast.clone(),
                g.channel.clone(),
                g.unit_casts.clone(),
                g.unit_channels.clone(),
                g.totems.clone(),
                g.currency_info.clone(),
                g.backpack_currencies.clone(),
                g.unused_currencies.clone(),
                g.currency_filter,
                g.movement.clone(),
                g.secrecy.clone(),
                g.specialization_index,
                g.loot_spec,
                g.dueler.clone(),
                g.incoming_resurrections.clone(),
                g.maw_buffs.clone(),
                g.predicted_cast_cost,
                g.masked_names_enabled,
                g.self_found_units.clone(),
                g.forever_experience_preset,
                g.user_waypoint,
                g.open_world_map_id,
                g.economy.clone(),
                g.systems.clone(),
                g.runtime_utils.clone(),
                g.bindings.clone(),
                g.usable_toys.clone(),
                g.collected_heirlooms.clone(),
            )
        });
        drop(s);
        if let Some(catalog) = &self.catalog_override {
            next.install_api_catalog(catalog.clone())?;
        }
        // Restore clock before replaying seed actions so any clock-relative seed
        // actions do not reset to t = 0, then overlay live pure-Rust runtime state.
        next.env.state.borrow_mut().clock = saved_clock;
        if !self.world_seed_log.is_empty() {
            next.apply_initial_actions(&self.world_seed_log)?;
        }
        {
            let mut next_state = next.env.state.borrow_mut();
            next_state.clock = saved_clock;
            let cvars_snapshot = saved_world.cvars.clone();
            next_state.world = saved_world;
            for (name, value) in cvars_snapshot {
                let SimState { cvars, world, .. } = &mut *next_state;
                cvars.set(world, &name, value);
            }
            next_state.bags = saved_bags;
            next_state.equipment = saved_equipment;
            next_state.spell_overlays = saved_overlays;
            next_state.challenge_active = saved_challenge;
            next_state.encounter_active = saved_encounter;
            next_state.pet_battle = saved_pet_battle;
            next_state.unit_maps = saved_unit_maps;
            next_state.unit_map_positions = saved_unit_positions;
            next_state.hardcore_realm = saved_hardcore;
            if let Some((
                offline_domain,
                committed_ranks,
                committed_selections,
                currency_balances,
                node_max_ranks,
                configs,
                active_config_id,
                auction_owned,
                auction_bids,
                auction_browse_results,
                auction_favorites,
                auction_replicate_items,
                quest_log,
                known_spells,
                spellbook_entries,
                spellbook_overrides,
                spell_cooldowns,
                spell_charges,
                cast,
                channel,
                unit_casts,
                unit_channels,
                totems,
                currency_info,
                backpack_currencies,
                unused_currencies,
                currency_filter,
                movement,
                secrecy,
                specialization_index,
                loot_spec,
                dueler,
                incoming_resurrections,
                maw_buffs,
                predicted_cast_cost,
                masked_names_enabled,
                self_found_units,
                forever_experience_preset,
                user_waypoint,
                open_world_map_id,
                economy,
                systems,
                runtime_utils,
                bindings,
                usable_toys,
                collected_heirlooms,
            )) = saved_gameplay
            {
                let g = &mut next_state.gameplay;
                g.offline_domain = offline_domain;
                g.talents.committed_ranks = committed_ranks;
                g.talents.committed_selections = committed_selections;
                g.talents.currency_balances = currency_balances;
                g.talents.node_max_ranks = node_max_ranks;
                g.talents.configs = configs;
                g.talents.active_config_id = active_config_id;
                g.auction_owned = auction_owned;
                g.auction_bids = auction_bids;
                g.auction_browse_results = auction_browse_results;
                g.auction_favorites = auction_favorites;
                g.auction_replicate_items = auction_replicate_items;
                g.quest_log = quest_log;
                g.known_spells = known_spells;
                g.spellbook_entries = spellbook_entries;
                g.spellbook_overrides = spellbook_overrides;
                g.spell_cooldowns = spell_cooldowns;
                g.spell_charges = spell_charges;
                g.cast = cast;
                g.channel = channel;
                g.unit_casts = unit_casts;
                g.unit_channels = unit_channels;
                g.totems = totems;
                g.currency_info = currency_info;
                g.backpack_currencies = backpack_currencies;
                g.unused_currencies = unused_currencies;
                g.currency_filter = currency_filter;
                g.movement = movement;
                g.secrecy = secrecy;
                g.specialization_index = specialization_index;
                g.loot_spec = loot_spec;
                g.dueler = dueler;
                g.incoming_resurrections = incoming_resurrections;
                g.maw_buffs = maw_buffs;
                g.predicted_cast_cost = predicted_cast_cost;
                g.masked_names_enabled = masked_names_enabled;
                g.self_found_units = self_found_units;
                g.forever_experience_preset = forever_experience_preset;
                g.user_waypoint = user_waypoint;
                g.open_world_map_id = open_world_map_id;
                g.economy = economy;
                g.systems = systems;
                g.runtime_utils = runtime_utils;
                g.bindings = bindings;
                g.usable_toys = usable_toys;
                g.collected_heirlooms = collected_heirlooms;
            }
        }
        for input in &self.inputs {
            match input {
                InputSource::Directory(root, toc) => {
                    let key = toc
                        .parent()
                        .and_then(|p| p.file_name())
                        .map(|n| n.to_string_lossy().to_ascii_lowercase());
                    let enabled_override = key
                        .as_deref()
                        .and_then(|k| enabled_overrides.get(k).copied());
                    next.load_addon_dir_with_enabled(root, Some(toc), enabled_override)?;
                }
                InputSource::Fragment(xml) => next.load_xml_fragment(xml)?,
            }
        }
        next.fire_startup_events()?;
        if reject_startup_lua_errors && !next.env.state.borrow().lua_errors.is_empty() {
            return Err(SessionError::Lua(next.lua_errors().join("\n")));
        }
        next.saved_variables_output = self.saved_variables_output.clone();
        next.generation = self.generation + 1;
        next.revision = self.revision + 1;
        Ok(next)
    }
    pub fn reload_atomic(&mut self) -> Result<u64, SessionError> {
        *self = self.build_reload_candidate()?;
        Ok(self.generation)
    }
    fn stamp_scene(&self, mut scene: FrameScene) -> FrameScene {
        scene.generation = self.generation;
        scene.revision = self.revision;
        scene.ui_scale = self.config.ui_scale;
        scene.pixel_ratio = 768. / (scene.physical_viewport.1.max(1) as f32 * self.config.ui_scale);
        scene
    }
    pub fn snapshot_scene(&self) -> FrameScene {
        let scene = self.env.emit_scene_interned();
        let epoch = (self.revision, self.env.state.borrow().widgets.hit_epoch());
        let mut cache = self.snapshot_hits.borrow_mut();
        if cache.as_ref().is_none_or(|(saved, _)| *saved != epoch) {
            let (saved, hits) = cache.get_or_insert_with(Default::default);
            *saved = epoch;
            hits.clone_from(&scene.hit_regions);
        }
        self.stamp_scene(scene)
    }
    pub fn snapshot_scene_with_resolver(
        &self,
        resolver: &mut dyn SceneTextureLookup,
    ) -> FrameScene {
        self.stamp_scene(self.env.emit_scene_with_lookup(resolver))
    }
    pub fn snapshot_visual_scene_with_resolver(
        &self,
        resolver: &mut dyn SceneTextureLookup,
    ) -> FrameScene {
        self.stamp_scene(self.env.emit_scene_visual_with_lookup(resolver))
    }
    pub fn frames_summary(&self) -> Vec<FrameSummary> {
        let mut s = self.env.state.borrow_mut();
        scene_emit::resolve_layout(&mut s);
        s.widgets
            .iter_ids()
            .filter_map(|id| s.widgets.get(id))
            .map(|f| summary(&s, f))
            .collect()
    }
    pub fn frame_by_id_or_name(&self, query: &str) -> Option<FrameSummary> {
        let mut s = self.env.state.borrow_mut();
        scene_emit::resolve_layout(&mut s);
        let f = query
            .parse()
            .ok()
            .and_then(|id| s.widgets.get(id))
            .or_else(|| s.widgets.get_by_name(query))?;
        Some(summary(&s, f))
    }
    pub fn inspect_point(&self, x: f32, y: f32) -> Vec<HitRegion> {
        let mut s = self.env.state.borrow_mut();
        scene_emit::resolve_layout(&mut s);
        let mut cache = self.snapshot_hits.borrow_mut();
        let epoch = (self.revision, s.widgets.hit_epoch());
        if cache.as_ref().is_none_or(|(saved, _)| *saved != epoch) {
            *cache = Some((epoch, scene_emit::hit_regions(&s)));
        }
        let (_, regions) = cache.as_ref().expect("hit regions populated");
        hit_test_regions(regions, UiPoint { x, y }, false)
            .into_iter()
            .cloned()
            .collect()
    }
    pub fn status(&self) -> SessionStatus {
        let scene = self.snapshot_scene();
        let s = self.env.state.borrow();
        let loaded: Vec<_> = s
            .addons
            .iter()
            .filter(|a| s.addons.is_loaded(&a.name))
            .collect();
        SessionStatus {
            generation: self.generation,
            revision: self.revision,
            profile: s.profile.clone(),
            boot_mode: s.boot_mode,
            boot_mode_reason: (s.boot_mode == BlizzardBootMode::OfflineMinimal
                && self.requested_mode != s.boot_mode)
                .then(|| "no local Blizzard UI source bound".into()),
            viewport: scene.physical_viewport,
            ui_scale: self.config.ui_scale,
            clock_us: s.clock.now_us,
            frame_count: s.widgets.iter_ids().count(),
            blizzard_addons_loaded: loaded
                .iter()
                .filter(|a| a.origin == SourceOrigin::Blizzard)
                .count(),
            loaded_addons: loaded.iter().map(|a| a.name.clone()).collect(),
            focused_editbox: input_dispatch::focused(&s),
            hovered_frame: s.hovered_frame(),
            lua_error_count: s.lua_errors.len(),
            world_hash: self.world_state().deterministic_hash(),
            scene_hash: scene.deterministic_hash(),
            event_trace_hash: self.event_trace_hash(),
        }
    }
    pub fn world_state(&self) -> WorldState {
        let s = self.env.state.borrow();
        let mut world = s.world.clone();
        world.api_stubs = s.stubs.rules.clone();
        world
    }
    pub fn event_trace(&self) -> Vec<EventRecord> {
        self.env.state.borrow().event_trace.clone()
    }
    pub fn event_trace_hash(&self) -> String {
        blake3::hash(
            &serde_json::to_vec(&self.env.state.borrow().event_trace)
                .expect("serializable event trace"),
        )
        .to_hex()
        .to_string()
    }
    pub fn coverage(&self) -> CoverageSummary {
        let mut c = self.env.state.borrow().coverage.clone();
        c.unsupported_3d_frames = self.snapshot_scene().unsupported_3d.len();
        c
    }
    pub fn lua_errors(&self) -> Vec<String> {
        self.env.state.borrow().lua_errors.clone()
    }
    pub fn prints(&self) -> Vec<String> {
        self.env.state.borrow().prints.clone()
    }
    pub fn addon_roots(&self) -> BTreeMap<String, PathBuf> {
        self.roots.clone()
    }
}
fn summary(s: &SimState, f: &Frame) -> FrameSummary {
    FrameSummary {
        frame_id: f.id,
        name: f.name.clone(),
        widget_type: f.widget_type.as_str().into(),
        parent_id: f.parent_id,
        shown: f.visible,
        visible: s.widgets.is_ancestor_visible(f.id),
        strata: f.frame_strata.as_str().into(),
        frame_level: f.frame_level,
        clips_children: f.clips_children,
        rect: scene_emit::screen_rect(s, f),
        scissor_rect: scene_emit::clip_rect(s, f)
            .map(scene_emit::scissor)
            .unwrap_or_default(),
        text: f.text.clone(),
        value: match f.widget_type {
            WidgetType::Slider => Some(f.slider_value as f32),
            WidgetType::StatusBar => Some(f.statusbar_value as f32),
            _ => None,
        },
        vertical_scroll: (f.widget_type == WidgetType::ScrollFrame)
            .then_some(f.scroll_vertical as f32),
        mouse_enabled: f.mouse_enabled,
        mouse_wheel_enabled: f.mouse_wheel_enabled,
    }
}
fn format_lua_vals(lua: &Lua, vals: &[Val]) -> String {
    vals.iter()
        .map(|v| match v {
            Val::Nil => "nil".to_owned(),
            Val::Bool(b) => b.to_string(),
            Val::Num(n) => {
                if n.fract() == 0.0 && n.abs() < 1e15 {
                    format!("{}", *n as i64)
                } else {
                    format!("{n}")
                }
            }
            Val::Str(_) => lua
                .val_as_bytes(*v)
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default(),
            Val::Table(_) => "<table>".to_owned(),
            Val::Function(_) => "<function>".to_owned(),
            Val::Userdata(_) => "<userdata>".to_owned(),
            Val::Thread(_) => "<thread>".to_owned(),
            Val::LightUserdata(_) => "<lightuserdata>".to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\t")
}

#[cfg(test)]
mod compiled_pack_tests {
    use super::*;
    use crate::loader::bytecode::{BytecodePack, XmlPack};

    #[test]
    fn disk_packs_replay_and_watch_reload_captures_live_globals() {
        let temp = tempfile::tempdir().unwrap();
        let addon = temp.path().join("CacheProbe");
        std::fs::create_dir(&addon).unwrap();
        std::fs::write(
            addon.join("CacheProbe.toc"),
            "## Interface: 120107\n## SavedVariables: CacheCounter\nmain.xml\nmain.lua",
        )
        .unwrap();
        std::fs::write(
            addon.join("main.xml"),
            r#"<Ui><Frame name="CacheFrame"><Scripts>
                <OnLoad>self.cacheSentinel = "cache-inline-replay"</OnLoad>
            </Scripts></Frame></Ui>"#,
        )
        .unwrap();
        std::fs::write(
            addon.join("main.lua"),
            "assert(CacheFrame.cacheSentinel); CacheCounter = 1; CacheTransient = 1",
        )
        .unwrap();
        let path = temp.path().join("test.lbc");
        let fresh = || {
            EmulateSession::with_ports(
                SessionConfig::default(),
                Arc::new(DirectorySource::default()),
                Arc::new(NullDataProvider),
                Rc::new(FallbackTextMeasurer),
                Arc::new(FallbackIntlProvider),
                BlizzardBootMode::OfflineMinimal,
                BytecodeCachePolicy::ReadWrite(path.clone()),
            )
            .unwrap()
        };
        let mut first = fresh();
        first.load_addon_dir(&addon, None).unwrap();
        first.fire_startup_events().unwrap();
        first
            .persist_compiled_packs(|p, b| std::fs::write(p, b))
            .unwrap();
        let mut lua = std::fs::read(&path).unwrap();
        let mut xml = std::fs::read(path.with_extension("lxml")).unwrap();
        let mut next = fresh();
        let pack = BytecodePack::from_bytes(&lua).unwrap();
        let marker = b"cache-inline-replay";
        assert!(
            pack.entries()
                .any(|(_, chunk)| chunk.windows(marker.len()).any(|value| value == marker))
        );
        next.seed_bytecode(&pack);
        next.seed_xml(XmlPack::from_bytes(&xml).unwrap());
        next.load_addon_dir(&addon, None).unwrap();
        next.fire_startup_events().unwrap();
        next.eval_addon_lua("assert(CacheCounter == 1); CacheCounter = 41; CacheTransient = 99")
            .unwrap();
        next.reload_atomic().unwrap();
        assert_eq!(
            next.eval_addon_lua("CacheCounter, CacheTransient").unwrap(),
            "41\t1"
        );
        next.persist_compiled_packs(|_, _| panic!("unchanged input recompiled"))
            .unwrap();
        *lua.last_mut().unwrap() ^= 1;
        *xml.last_mut().unwrap() ^= 1;
        assert!(BytecodePack::from_bytes(&lua).is_none());
        assert!(XmlPack::from_bytes(&xml).is_none());
    }
}
