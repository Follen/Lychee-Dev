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
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};
use thiserror::Error;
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

pub struct EmulateSession {
    config: SessionConfig,
    env: WowLuaEnv,
    base: Arc<dyn SourceLayer>,
    inputs: Vec<InputSource>,
    roots: BTreeMap<String, PathBuf>,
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
            env.exec(include_str!("compat/offline.lua"))?;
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
            inputs: Vec::new(),
            generation: 1,
            revision: 0,
            requested_mode: mode,
        };
        session.set_scale(session.config.ui_scale)?;
        Ok(session)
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
            s.widgets.propagate_effective_scale(id, 1.);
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

    pub fn has_pending_tick(&self) -> bool {
        use crate::{c_api::on_update::OnUpdateMode, event::ScriptHandler};
        let s = self.env.state.borrow();
        !s.events.is_empty()
            || s.pending_timers
            || s.gameplay
                .timed_signal_maps
                .values()
                .any(|map| !map.signals.is_empty())
            || s.animation_groups.values().any(|g| g.playing && !g.paused)
            || s.widgets.iter_ids().any(|id| {
                let f = s.widgets.get(id).unwrap();
                (f.on_update_mode != OnUpdateMode::Disabled
                    && s.scripts.get(id, ScriptHandler::OnUpdate).is_some()
                    && (!f.on_update_mode.requires_visibility()
                        || s.widgets.is_ancestor_visible(id)))
                    || (f.cooldown_duration > 0.
                        && f.cooldown_start + f.cooldown_duration > s.clock.seconds()
                        && s.widgets.is_ancestor_visible(id))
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

    pub fn load_addon_dir(
        &mut self,
        root: &Path,
        toc: Option<&Path>,
    ) -> Result<LoadedAddonReport, SessionError> {
        let (layer, path) = DirectorySource::mount(
            self.env.state.borrow().source.clone(),
            root,
            toc,
            &self.config.profile,
        )?;
        let catalog = loader::AddonCatalog::discover(&layer, &self.config.profile)?;
        let addon = catalog
            .get(&layer.name)
            .ok_or_else(|| SessionError::Toc("missing selected addon".into()))?
            .clone();
        let name = addon.name.clone();
        let count = addon.manifest.files.len();
        let start = {
            let mut s = self.env.state.borrow_mut();
            s.addons.add(addon)?;
            s.source = Arc::new(layer);
            s.lua_errors.len()
        };
        self.env.lua.reset_instruction_count();
        self.env.load_addon(&name)?;
        self.roots
            .insert(name.clone(), path.parent().unwrap().to_owned());
        self.inputs
            .push(InputSource::Directory(root.to_owned(), path.clone()));
        self.revision += 1;
        Ok(LoadedAddonReport {
            addon_name: name,
            toc_path: path.display().to_string(),
            files_loaded: count,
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
    pub fn apply_actions(&mut self, actions: &[AdminAction]) -> Result<ApplyReceipt, SessionError> {
        let trace_start = self.env.state.borrow().event_trace.len();
        let err_start = self.env.state.borrow().lua_errors.len();
        for action in actions {
            match action {
                AdminAction::SetUnitHealth { unit, current, max } => {
                    let max_changed =
                        {
                            let mut guard = self.env.state.borrow_mut();
                            let entry =
                                guard.world.units.entry(unit.clone()).or_insert_with(|| {
                                    UnitRecord {
                                        guid: format!("Creature-0000-{unit}"),
                                        name: unit.clone(),
                                        class_file: "WARRIOR".to_owned(),
                                        level: 80,
                                        health: *current,
                                        max_health: *max,
                                        power: 0,
                                        max_power: 0,
                                        power_type: 0,
                                    }
                                });
                            let prev_max = entry.max_health;
                            entry.health = *current;
                            entry.max_health = *max;
                            prev_max != *max
                        };
                    self.fire_event("UNIT_HEALTH", &[serde_json::Value::String(unit.clone())])?;
                    if max_changed {
                        self.fire_event(
                            "UNIT_MAXHEALTH",
                            &[serde_json::Value::String(unit.clone())],
                        )?;
                    }
                }
                AdminAction::SetUnitPower {
                    unit,
                    power_type,
                    current,
                    max,
                } => {
                    let max_changed =
                        {
                            let mut guard = self.env.state.borrow_mut();
                            let entry =
                                guard.world.units.entry(unit.clone()).or_insert_with(|| {
                                    UnitRecord {
                                        guid: format!("Creature-0000-{unit}"),
                                        name: unit.clone(),
                                        class_file: "MAGE".to_owned(),
                                        level: 80,
                                        health: 100,
                                        max_health: 100,
                                        power: *current,
                                        max_power: *max,
                                        power_type: *power_type,
                                    }
                                });
                            let prev_max = entry.max_power;
                            entry.power_type = *power_type;
                            entry.power = *current;
                            entry.max_power = *max;
                            prev_max != *max
                        };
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
                AdminAction::SetCombat { in_combat } => {
                    let prev = {
                        let mut guard = self.env.state.borrow_mut();
                        let p = guard.world.in_combat;
                        guard.world.in_combat = *in_combat;
                        p
                    };
                    if prev != *in_combat {
                        let ev = if *in_combat {
                            "PLAYER_REGEN_DISABLED"
                        } else {
                            "PLAYER_REGEN_ENABLED"
                        };
                        self.fire_event(ev, &[])?;
                    }
                }
                AdminAction::SetTarget { unit_guid } => {
                    self.env.state.borrow_mut().world.target_guid = unit_guid.clone();
                    self.fire_event("PLAYER_TARGET_CHANGED", &[])?;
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
                    let aura_id = {
                        let mut guard = self.env.state.borrow_mut();
                        let aid = guard.world.next_aura_instance_id;
                        guard.world.next_aura_instance_id += 1;
                        let now_sec = guard.clock.seconds();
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
                        aid
                    };
                    self.fire_event(
                        "UNIT_AURA",
                        &[
                            serde_json::Value::String(unit.clone()),
                            serde_json::json!({ "addedAuras": [{ "auraInstanceID": aura_id }] }),
                        ],
                    )?;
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
                    self.fire_event("CVAR_UPDATE", &[name.clone().into(), value.clone().into()])?;
                    if name.eq_ignore_ascii_case("uiScale") {
                        self.fire_event("UI_SCALE_CHANGED", &[])?;
                    }
                }
                AdminAction::StubApi { .. } | AdminAction::ClearApiStub { .. } => {
                    self.env.apply_stub(action.clone())?
                }
                AdminAction::Slash { command, args } => {
                    self.run_slash_command(command, args)?;
                }
            }
        }
        self.revision += 1;
        let status = self.status();
        let s = self.env.state.borrow();
        Ok(ApplyReceipt {
            generation: self.generation,
            revision: self.revision,
            world_hash: status.world_hash,
            scene_hash: status.scene_hash,
            event_trace_hash: status.event_trace_hash,
            events_fired: s.event_trace.len() - trace_start,
            lua_errors: s.lua_errors[err_start..].to_vec(),
        })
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
        if result.dirty {
            self.revision += 1;
        }
        result
    }
    pub fn dispatch_input(&mut self, input: HostInputEvent) -> Result<(), SessionError> {
        self.env.lua.reset_instruction_count();
        self.env.dispatch_input(&input)?;
        self.revision += 1;
        Ok(())
    }
    pub fn run_slash_command(&mut self, command: &str, args: &str) -> Result<bool, SessionError> {
        self.env.lua.reset_instruction_count();
        let handled = self.env.dispatch_slash(&format!("{command} {args}"))?;
        crate::c_api::timer::advance(self.env.lua.state_mut())?;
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
        let snapshot = serde_json::to_value(self.world_state())
            .map_err(|e| SessionError::InvalidState(e.to_string()))?;
        let world = json_to_lua_value(lua.state_mut(), snapshot);
        lua.set_global_val("A_Admin", world)?;
        lua.exec("local units=A_Admin.units; function UnitHealth(u) return units[u] and units[u].health end; function UnitHealthMax(u) return units[u] and units[u].max_health end; function InCombatLockdown() return A_Admin.in_combat end")?;
        let f = lua.load_bytes(format!("return {code}").as_bytes(), "=(probe)")?;
        let vals = lua.call_function_traced(&f, &[])?;
        Ok(format_lua_vals(&lua, &vals))
    }
    pub fn build_reload_candidate(&self) -> Result<Self, SessionError> {
        let source = self
            .base
            .refreshed()
            .map_err(SessionError::InvalidState)?
            .unwrap_or_else(|| self.base.clone());
        let s = self.env.state.borrow();
        let mut next = Self::with_ports(
            self.config.clone(),
            source,
            s.data_provider.clone(),
            s.text_measurer.clone(),
            s.intl_provider.clone(),
            self.requested_mode,
            s.cache_policy.clone(),
        )?;
        next.env.state.borrow_mut().seed_bytecode(&s.chunks);
        drop(s);
        if let Some(catalog) = &self.catalog_override {
            next.install_api_catalog(catalog.clone())?;
        }
        for input in &self.inputs {
            match input {
                InputSource::Directory(root, toc) => {
                    next.load_addon_dir(root, Some(toc))?;
                }
                InputSource::Fragment(xml) => next.load_xml_fragment(xml)?,
            }
        }
        next.fire_startup_events()?;
        if !next.env.state.borrow().lua_errors.is_empty() {
            return Err(SessionError::Lua(next.lua_errors().join("\n")));
        }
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
        self.stamp_scene(self.env.emit_scene_interned())
    }
    pub fn snapshot_scene_with_resolver(
        &self,
        resolver: &mut dyn SceneTextureLookup,
    ) -> FrameScene {
        self.stamp_scene(self.env.emit_scene_with_lookup(resolver))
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
        hit_test_regions(&scene_emit::hit_regions(&s), UiPoint { x, y }, false)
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
