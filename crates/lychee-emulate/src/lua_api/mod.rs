// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/env.rs, GPL-3.0-only).
pub mod animation;
pub(crate) mod animation_runtime;
mod bit;
pub(crate) mod editbox_update;
pub(crate) mod encoding;
pub(crate) mod fonts;
pub mod frame;
pub mod global_slots;
pub mod globals;
pub mod hot_literals;
pub mod message_frame;
pub mod methods;
mod security;
pub mod simple_html;
mod string_format;
pub mod stub_api;
pub mod tooltip;
pub mod wrath_arguments;
use crate::{
    BytecodeCachePolicy, CoverageSummary, DataProvider, IntlProvider, ManualClock, RuntimeProfile,
    SourceLayer, TextMeasurer, UiSize, WorldState,
    cvars::CVarStorage,
    event::{EventQueue, ScriptRegistry},
    loader::AddonCatalog,
    saved_vars::SavedVariables,
    widget::WidgetRegistry,
    xml::XmlTemplateStore,
};
use lychee_lua_vm::{
    Lua, LuaApiMut, LuaResult, StdLib, Val, runtime_error,
    vm::{gc::arena::GcRef, state::LuaState, table::Table},
};
use std::{
    cell::{Ref, RefCell, RefMut},
    rc::Rc,
    sync::Arc,
};

type CachedHitGrid = (u64, u32, u32, Arc<crate::input_dispatch::HitGrid>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorShape {
    #[default]
    Arrow,
    IBeam,
    Hand,
    SizeAll,
    SizeNwSe,
    SizeNeSw,
    SizeWe,
    SizeNs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeAnchor {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

impl ResizeAnchor {
    pub fn from_wow_str(point: &str) -> Self {
        match point.trim().to_ascii_uppercase().as_str() {
            "TOPLEFT" => Self::TopLeft,
            "TOP" => Self::Top,
            "TOPRIGHT" => Self::TopRight,
            "RIGHT" => Self::Right,
            "BOTTOM" => Self::Bottom,
            "BOTTOMLEFT" => Self::BottomLeft,
            "LEFT" => Self::Left,
            _ => Self::BottomRight,
        }
    }

    pub const fn cursor_shape(self) -> CursorShape {
        match self {
            Self::TopLeft | Self::BottomRight => CursorShape::SizeNwSe,
            Self::TopRight | Self::BottomLeft => CursorShape::SizeNeSw,
            Self::Left | Self::Right => CursorShape::SizeWe,
            Self::Top | Self::Bottom => CursorShape::SizeNs,
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SoundSource {
    Lua,
    AuraSound,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct RecordedSound {
    pub source: SoundSource,
    pub handle: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sound_kit_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sound_file_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    pub channel: String,
    pub clock_sec: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aura_sound_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spell_id: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundRequest {
    pub handle: u32,
    pub sound_kit_id: Option<u32>,
    pub file: Option<String>,
    pub channel: String,
}

pub struct SimState {
    pub profile: RuntimeProfile,
    pub gameplay: crate::c_api::gameplay::SessionGameplay,
    pub widgets: WidgetRegistry,
    pub(crate) scene_scratch: crate::scene_emit::SceneScratch,
    pub templates: XmlTemplateStore,
    pub world: WorldState,
    pub(crate) pending_timers: bool,
    pub clock: ManualClock,
    pub cvars: CVarStorage,
    pub saved_variables: SavedVariables,
    pub stubs: stub_api::StubApiRegistry,
    pub events: EventQueue,
    pub scripts: ScriptRegistry,
    pub event_trace: Vec<crate::EventRecord>,
    pub prints: Vec<String>,
    pub lua_errors: Vec<String>,
    pub error_callstack_height: Option<f64>,
    pub coverage: CoverageSummary,
    pub source: Arc<dyn SourceLayer>,
    pub data_provider: Arc<dyn DataProvider>,
    pub text_measurer: Rc<dyn TextMeasurer>,
    pub intl_provider: Arc<dyn IntlProvider>,
    pub(crate) modules: crate::loader::modules::Modules,
    pub boot_mode: crate::BlizzardBootMode,
    pub catalog: Arc<crate::ApiCatalogOverlay>,
    pub cache_policy: BytecodeCachePolicy,
    pub(crate) chunks: crate::loader::bytecode::BytecodePack,
    pub(crate) started: bool,
    pub(crate) booting: bool,
    boot_error: Option<String>,
    pub addons: AddonCatalog,
    pub viewport: UiSize,
    pub(crate) addon_message_prefixes: crate::c_api::social::AddonMessagePrefixes,
    pub ui_reload_requested: bool,
    /// Unix timestamp at virtual clock zero.
    pub epoch_seconds: i64,
    /// Bags indexed by bag ID. Each vector contains the actual slots, including empty ones.
    pub bags: std::collections::BTreeMap<i32, Vec<Option<(u32, u32)>>>,
    pub equipment: std::collections::BTreeMap<String, std::collections::BTreeMap<u32, u32>>,
    pub(crate) attribute_owners:
        std::collections::BTreeMap<u64, lychee_lua_vm::vm::proto::ProtoRef>,
    pub nameplates: std::collections::BTreeMap<String, u64>,
    /// Connected gamepad sticks in native index order (name, x, y). None means disconnected.
    pub hardcore_realm: bool,
    pub(crate) gamepad_free_look_hover: bool,
    pub gamepad_sticks: Option<Vec<(String, f64, f64)>>,
    pub unit_map_positions: std::collections::BTreeMap<(u32, String), (f64, f64)>,
    pub unit_maps: std::collections::BTreeMap<String, u32>,
    pub(crate) spell_overlays: std::collections::BTreeSet<u32>,
    pub(crate) pet_battle: bool,
    pub(crate) challenge_active: bool,
    pub(crate) encounter_active: bool,
    pub(crate) super_track: crate::c_api::map::super_track::SuperTrackState,
    pub tooltips: crate::fx_hash::FxHashMap<u64, tooltip::TooltipData>,
    pub message_frames: crate::fx_hash::FxHashMap<u64, message_frame::MessageFrameData>,
    pub animation_groups: std::collections::BTreeMap<u64, animation::AnimGroupState>,
    pub anim_frame_to_group: crate::fx_hash::FxHashMap<u64, u64>,
    pub anim_frame_to_anim: crate::fx_hash::FxHashMap<u64, (u64, usize)>,
    pub(crate) pointer: crate::input_dispatch::mouse::PointerState,
    pub(crate) clipboard: crate::input_dispatch::MemoryClipboard,
    cached_hit_grid: RefCell<Option<CachedHitGrid>>,
    cached_active_on_update: RefCell<Option<(u64, u64, Vec<u64>)>>,
    visual_epoch: u64,
    top_levels: crate::fx_hash::FxHashMap<u64, u64>,
    show_sequence: u64,
    pub(crate) active_drag_frame: Option<u64>,
    pub(crate) active_size_frame: Option<(u64, ResizeAnchor)>,
    pub(crate) custom_cursor: Option<String>,
    pub(crate) pending_sounds: Vec<SoundRequest>,
    pub(crate) sound_log: Vec<RecordedSound>,
    pub(crate) stopped_sounds: Vec<u32>,
    pub(crate) fstack_enabled: bool,
    pub(crate) next_sound_handle: u32,
    pub(crate) combat_log_event: Vec<serde_json::Value>,
    pub(crate) clamp_inset_access_input: crate::widget::ClampInsetAccessInput,
    pub(crate) next_script: i32,
    pub(crate) construction_depth: u16,
    pub(crate) offline_contract_overlaps: std::collections::BTreeSet<(&'static str, &'static str)>,
}

impl SimState {
    pub(crate) fn push_sound_log(&mut self, record: RecordedSound) {
        if self.sound_log.len() >= 512 {
            self.sound_log.remove(0);
        }
        self.sound_log.push(record);
    }

    pub(crate) fn bump_visual_epoch(&mut self) {
        self.visual_epoch = self.visual_epoch.wrapping_add(1);
    }

    pub fn visual_epoch(&self) -> u64 {
        self.visual_epoch
            .wrapping_add(self.widgets.visual_epoch())
            .wrapping_add(self.cvars.epoch())
    }

    pub(crate) fn active_on_update_ids(&self) -> Vec<u64> {
        use crate::c_api::on_update::OnUpdateMode;
        let key = (
            self.widgets.visibility_epoch(),
            self.scripts.on_update_epoch(),
        );
        if let Some((ve, oe, ref ids)) = *self.cached_active_on_update.borrow()
            && (ve, oe) == key
        {
            return ids.clone();
        }
        let ids: Vec<u64> = self
            .scripts
            .on_update_ids()
            .filter(|&id| {
                self.widgets.get(id).is_some_and(|f| {
                    f.on_update_mode != OnUpdateMode::Disabled
                        && (!f.on_update_mode.requires_visibility()
                            || self.widgets.is_ancestor_visible(id))
                })
            })
            .collect();
        *self.cached_active_on_update.borrow_mut() = Some((key.0, key.1, ids.clone()));
        ids
    }

    pub(crate) fn hit_grid(&self) -> Arc<crate::input_dispatch::HitGrid> {
        let key = (
            self.widgets.hit_epoch(),
            self.viewport.width.to_bits(),
            self.viewport.height.to_bits(),
        );
        if let Some((e, w, h, ref grid)) = *self.cached_hit_grid.borrow()
            && (e, w, h) == key
        {
            return Arc::clone(grid);
        }
        let grid = Arc::new(crate::input_dispatch::HitGrid::from_state(self));
        *self.cached_hit_grid.borrow_mut() = Some((key.0, key.1, key.2, Arc::clone(&grid)));
        grid
    }
    pub(crate) fn modules_enabled(&self) -> bool {
        self.profile.source_family.is_mainline_family()
            || self.profile.source_family == crate::SourceFamily::WrathTitan
    }
    pub fn clock_elapsed(&self) -> std::time::Duration {
        std::time::Duration::from_micros(self.clock.now_us)
    }
    pub(crate) fn resolve_rect_if_dirty(&mut self, id: u64) {
        if let Some(f) = self.widgets.get_mut(id)
            && f.widget_type == crate::widget::WidgetType::FontString
        {
            crate::layout::measure_font_string(f, self.text_measurer.as_ref());
        }
        let layout = crate::layout::compute_frame_rect_cached(
            &self.widgets,
            id,
            self.viewport.width,
            self.viewport.height,
            &mut Default::default(),
        );
        if let Some(f) = self.widgets.get_mut(id) {
            f.layout_rect = Some(layout.rect);
            f.rect_valid = layout.rect_valid;
        }
        self.widgets.mark_layout_resolved(id);
        self.widgets.note_layout_size(id);
    }
    pub fn new(
        profile: RuntimeProfile,
        source: Arc<dyn SourceLayer>,
        data_provider: Arc<dyn DataProvider>,
        text_measurer: Rc<dyn TextMeasurer>,
        intl_provider: Arc<dyn IntlProvider>,
    ) -> LuaResult<Self> {
        let widgets = WidgetRegistry::for_profile(&profile);
        let mut templates = XmlTemplateStore::for_family(profile.source_family);
        templates.register_intrinsic_templates();
        let addons = AddonCatalog::discover(source.as_ref(), &profile)?;
        let mut cvars = CVarStorage::default();
        if profile.source_family == crate::SourceFamily::Mainline {
            for &(name, value, _) in crate::cvars::RETAIL_UI_DEFAULTS {
                cvars.register(name, value);
            }
        }
        cvars.register("lastTalkedToGM", "");
        if profile.source_family.is_mainline_family() {
            cvars.register("userFontScale", "1");
            cvars.register("userFontScaleGlue", "1");
        }
        let mut world = WorldState::default();
        world
            .cvars
            .insert("textLocale".into(), profile.locale.clone());
        let boot_mode = if addons
            .iter()
            .any(|a| a.origin == crate::SourceOrigin::Blizzard)
        {
            crate::BlizzardBootMode::FullGame
        } else {
            crate::BlizzardBootMode::OfflineMinimal
        };
        let player_map = match profile.source_family {
            crate::SourceFamily::Mainline => 2339,
            crate::SourceFamily::Forever => 1436,
            crate::SourceFamily::Mists => 37,
            _ => 1429,
        };
        let catalog = source.api_catalog().unwrap_or_default();
        let gameplay = crate::c_api::gameplay::SessionGameplay::new(profile.source_family);
        Ok(Self {
            boot_mode,
            catalog,
            modules: Default::default(),
            profile,
            widgets,
            scene_scratch: Default::default(),
            templates,
            world,
            pending_timers: false,
            clock: ManualClock::new(),
            cvars,
            saved_variables: Default::default(),
            stubs: Default::default(),
            events: EventQueue::new(),
            scripts: ScriptRegistry::new(),
            attribute_owners: Default::default(),
            prints: Vec::new(),
            event_trace: Vec::new(),
            lua_errors: Vec::new(),
            error_callstack_height: None,
            coverage: Default::default(),
            source,
            data_provider,
            text_measurer,
            intl_provider,
            cache_policy: BytecodeCachePolicy::Disabled,
            chunks: Default::default(),
            gameplay,
            started: false,
            booting: false,
            boot_error: None,
            addons,
            viewport: UiSize {
                width: 1920.,
                height: 1080.,
            },
            addon_message_prefixes: Default::default(),
            epoch_seconds: 0,
            ui_reload_requested: false,
            bags: std::collections::BTreeMap::from([(0, vec![None; 16])]),
            equipment: Default::default(),
            nameplates: Default::default(),
            hardcore_realm: false,
            gamepad_free_look_hover: true,
            gamepad_sticks: None,
            unit_map_positions: Default::default(),
            unit_maps: [(String::from("player"), player_map)].into(),
            spell_overlays: Default::default(),
            pet_battle: false,
            challenge_active: false,
            encounter_active: false,
            super_track: Default::default(),
            tooltips: Default::default(),
            message_frames: Default::default(),
            animation_groups: Default::default(),
            anim_frame_to_group: Default::default(),
            anim_frame_to_anim: Default::default(),
            active_drag_frame: None,
            active_size_frame: None,
            custom_cursor: None,
            pending_sounds: Vec::new(),
            sound_log: Vec::new(),
            stopped_sounds: Vec::new(),
            fstack_enabled: false,
            next_sound_handle: 1,
            combat_log_event: Vec::new(),
            pointer: Default::default(),
            clipboard: Default::default(),
            cached_hit_grid: RefCell::new(None),
            cached_active_on_update: RefCell::new(None),
            visual_epoch: 0,
            top_levels: Default::default(),
            show_sequence: 0,
            clamp_inset_access_input: Default::default(),
            construction_depth: 0,
            next_script: 1,
            offline_contract_overlaps: Default::default(),
        })
    }
}

pub struct WowLuaEnv {
    pub lua: Lua,
    pub state: Rc<RefCell<SimState>>,
    pub hot_literals: hot_literals::HotLiteralHandles,
    pub global_slots: global_slots::GlobalSlotTable,
}
impl WowLuaEnv {
    pub fn new(sim: SimState) -> LuaResult<Self> {
        let mut lua = Lua::new_with(
            StdLib::BASE | StdLib::STRING | StdLib::TABLE | StdLib::MATH | StdLib::COROUTINE,
        )?;
        let state = Rc::new(RefCell::new(sim));
        lua.state_mut().set_app_data(state.clone());
        lua.state_mut().taint_mode = true;
        lychee_lua_vm::table_security::register_table_security(&mut lua)?;
        let secure_primitives =
            ["settablesecurity", "secretunwrap"].map(|name| (name, lua.get_global_val(name)));
        for (name, value) in secure_primitives {
            methods::registry_set(lua.state_mut(), name, value);
        }
        for name in [
            "debug",
            "dofile",
            "loadfile",
            "secretunwrap",
            "settablesecurity",
        ] {
            lua.set_global_val(name, Val::Nil)?;
        }
        // Keep the VM's native wrapping operation only on builds that publish it.
        if !state
            .borrow()
            .catalog
            .global_functions
            .contains("secretwrap")
        {
            lua.set_global_val("secretwrap", Val::Nil)?;
        }
        bit::register_all(&mut lua)?;
        string_format::patch_string_format(&mut lua)?;
        let profile = state.borrow().profile.clone();
        crate::compat::install(&mut lua, &profile)?;
        crate::c_api::install(&mut lua, &profile)?;
        if state.borrow().modules_enabled() {
            crate::loader::modules::install(lua.state_mut())?;
        }
        globals::install(&mut lua)?;
        frame::install(&mut lua)?;
        fonts::register_all(&mut lua)?;
        crate::startup::bind_roots(lua.state_mut())?;
        security::register_environment_helpers(&mut lua)?;
        security::init_secure_env(lua.state_mut())?;
        let hot_literals = hot_literals::HotLiteralRegistry::install(lua.state_mut());
        let global_slots = global_slots::install(lua.state_mut());
        lua.state_mut().callback_error_reporter = Some(report_secure_range_error);
        Ok(Self {
            lua,
            state,
            hot_literals,
            global_slots,
        })
    }
    /// Documented functions that this VM has no implementation for.
    pub fn api_gaps(&mut self) -> Vec<String> {
        let ch = self.state.borrow().profile.channel;
        let state = self.lua.state_mut();
        let catalog = self.state.borrow().catalog.clone();
        let mut gaps = Vec::new();
        for (ns, names) in &catalog.namespaces {
            let table = methods::table_get(state, Val::Table(state.global), ns);
            let pending = crate::c_api::pending_methods(state, table);
            let is_deferred = matches!(table, Val::Table(t) if state.gc.tables.get(t).is_some_and(|tb| tb.deferred_fields_name().is_some()));
            for name in names {
                let method = name.rsplit('.').next().unwrap_or(name);
                let present = if is_deferred {
                    pending
                        .as_ref()
                        .is_some_and(|methods| methods.iter().any(|(name, _)| *name == method))
                        || crate::c_api::offline_contracts::has_contract(ch, ns, method)
                } else {
                    matches!(methods::table_get(state, table, method), Val::Function(_))
                };
                if !present {
                    gaps.push(format!("{ns}.{method}"));
                }
            }
        }
        gaps
    }
    pub fn exec(&mut self, source: &str) -> LuaResult<()> {
        self.lua.exec(source)
    }
    pub fn boot(&mut self) -> LuaResult<()> {
        if let Some(error) = &self.state.borrow().boot_error {
            return Err(runtime_error(error.clone()));
        }
        crate::startup::boot(self.lua.state_mut()).inspect_err(|e| {
            let mut state = self.state.borrow_mut();
            let message = e.to_string();
            state.lua_errors.push(message.clone());
            state.boot_error = Some(message);
        })
    }
    pub fn dispatch_slash(&mut self, command: &str) -> LuaResult<bool> {
        let state = self.lua.state_mut();
        let handler = methods::registry_get(state, "slash.dispatch");
        let command = methods::create_string(state, command);
        methods::call_function_state(state, handler, &[command])
            .map(|v| matches!(v, Val::Bool(true)))
            .inspect_err(|e| self.state.borrow_mut().lua_errors.push(e.to_string()))
    }
    pub fn capture_saved_variables(&mut self, addon: &str) -> LuaResult<()> {
        let mut s = self.state.borrow_mut();
        let entry = s
            .addons
            .get(addon)
            .filter(|_| s.addons.is_loaded(addon))
            .ok_or_else(|| runtime_error("addon is not loaded"))?;
        let account = entry.manifest.saved_variables.clone();
        let character = entry.manifest.character_variables.clone();
        let account = SavedVariables::encode(self.lua.state_mut(), &account)?;
        let character = SavedVariables::encode(self.lua.state_mut(), &character)?;
        s.saved_variables.import(addon, false, account);
        s.saved_variables.import(addon, true, character);
        Ok(())
    }
    pub fn capture_all_saved_variables(&mut self) -> SavedVariables {
        let (mut snapshot, targets) = {
            let s = self.state.borrow();
            let targets = s
                .addons
                .iter()
                .filter(|a| {
                    s.addons.is_loaded(&a.name)
                        && (!a.manifest.saved_variables.is_empty()
                            || !a.manifest.character_variables.is_empty())
                })
                .map(|a| {
                    (
                        a.name.clone(),
                        a.manifest.saved_variables.clone(),
                        a.manifest.character_variables.clone(),
                    )
                })
                .collect::<Vec<_>>();
            (s.saved_variables.clone(), targets)
        };
        for (name, account_vars, character_vars) in targets {
            if !account_vars.is_empty() {
                let encoded = SavedVariables::encode_lossy(self.lua.state_mut(), &account_vars);
                if !encoded.is_empty() {
                    snapshot.import(&name, false, encoded);
                }
            }
            if !character_vars.is_empty() {
                let encoded = SavedVariables::encode_lossy(self.lua.state_mut(), &character_vars);
                if !encoded.is_empty() {
                    snapshot.import(&name, true, encoded);
                }
            }
        }
        self.state.borrow_mut().saved_variables = snapshot.clone();
        snapshot
    }
    pub fn addon_enabled_overrides(&self) -> std::collections::BTreeMap<String, bool> {
        self.state
            .borrow()
            .addons
            .iter()
            .map(|a| (a.name.to_ascii_lowercase(), a.manifest.enabled))
            .collect()
    }
    pub fn load_addon(&mut self, name: &str) -> LuaResult<()> {
        crate::loader::load(self.lua.state_mut(), name)
    }
    pub fn fire_script(&mut self, id: u64, script: &str, args: &[Val]) -> LuaResult<()> {
        frame::fire(self.lua.state_mut(), id, script, args)
    }
    pub fn advance_us(&mut self, delta: u64) -> LuaResult<()> {
        crate::startup::advance(self.lua.state_mut(), delta)
            .inspect_err(|e| self.state.borrow_mut().lua_errors.push(e.to_string()))
    }
    pub fn resize(&mut self, size: UiSize) -> LuaResult<()> {
        if !size.width.is_finite()
            || !size.height.is_finite()
            || size.width <= 0.
            || size.height <= 0.
        {
            return Err(runtime_error("invalid viewport"));
        }
        let mut s = self.state.borrow_mut();
        s.viewport = size;
        s.widgets.set_layout_physical_height(size.height);
        s.widgets.invalidate_editbox_presentations();
        Ok(())
    }
    pub fn apply_stub(&mut self, action: crate::AdminAction) -> LuaResult<()> {
        stub_api::apply(self.lua.state_mut(), action)
    }
}
pub(crate) fn sim(state: &LuaState) -> LuaResult<Ref<'_, SimState>> {
    state
        .app_data::<Rc<RefCell<SimState>>>()
        .ok_or_else(|| runtime_error("missing simulation"))?
        .try_borrow()
        .map_err(|_| runtime_error("simulation is busy"))
}
pub(crate) fn sim_mut(state: &LuaState) -> LuaResult<RefMut<'_, SimState>> {
    state
        .app_data::<Rc<RefCell<SimState>>>()
        .ok_or_else(|| runtime_error("missing simulation"))?
        .try_borrow_mut()
        .map_err(|_| runtime_error("simulation is busy"))
}
pub(crate) fn ensure_namespace(state: &mut LuaState, name: &str) -> LuaResult<GcRef<Table>> {
    match state.try_global_val(name)? {
        Val::Table(t) => {
            state.prepare_table_fields(t)?;
            Ok(t)
        }
        Val::Nil => {
            let t = state.gc.alloc_table(Table::new());
            state.set_global_val(name, Val::Table(t))?;
            Ok(t)
        }
        _ => Err(runtime_error("expected namespace table")),
    }
}

fn report_secure_range_error(state: &mut LuaState, error: Val) {
    // Suppress internal secure Blizzard EventRegistry startup assertions during
    // `startup::boot` so full_game Base UI boot matches pre-existing readiness guarantees;
    // all addon (tainted) and post-boot secureexecuterange errors route through `geterrorhandler()`.
    if sim(state).is_ok_and(|h| h.booting) && lychee_lua_vm::api::state_is_secure(state) {
        return;
    }
    // Route `secureexecuterange` callback errors through WoW's active `geterrorhandler()`
    // rather than synthesizing `LUA_WARNING` (which is a distinct API warning event).
    if let Ok(get_eh) = state.try_global_val("geterrorhandler")
        && matches!(get_eh, Val::Function(_))
    {
        let base = state.top;
        state.ensure_stack(2);
        state.stack_set(base, get_eh);
        state.top = base + 1;
        if state.call_function(base, 1).is_ok() {
            let handler = state.stack_get(base);
            state.top = base;
            if matches!(handler, Val::Function(_)) {
                state.ensure_stack(2);
                state.stack_set(base, handler);
                state.stack_set(base + 1, error);
                state.top = base + 2;
                let _ = state.call_function(base, 0);
                state.top = base;
                return;
            }
        }
        state.top = base;
    }
    let text = methods::val_to_string(state, error).unwrap_or_else(|| format!("{error}"));
    if let Ok(mut host) = sim_mut(state) {
        host.lua_errors
            .push(format!("secureexecuterange callback: {text}"));
    }
}
