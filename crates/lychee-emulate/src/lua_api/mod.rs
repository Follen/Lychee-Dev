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

pub struct SimState {
    pub profile: RuntimeProfile,
    pub gameplay: crate::GameplayState,
    pub widgets: WidgetRegistry,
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
    pub tooltips: std::collections::HashMap<u64, tooltip::TooltipData>,
    pub message_frames: std::collections::HashMap<u64, message_frame::MessageFrameData>,
    pub animation_groups: std::collections::BTreeMap<u64, animation::AnimGroupState>,
    pub anim_frame_to_group: std::collections::HashMap<u64, u64>,
    pub anim_frame_to_anim: std::collections::HashMap<u64, (u64, usize)>,
    pub(crate) pointer: crate::input_dispatch::mouse::PointerState,
    pub(crate) clipboard: crate::input_dispatch::MemoryClipboard,
    top_levels: std::collections::HashMap<u64, u64>,
    show_sequence: u64,
    pub(crate) active_drag_frame: Option<u64>,
    pub(crate) clamp_inset_access_input: crate::widget::ClampInsetAccessInput,
    pub(crate) next_script: i32,
    pub(crate) construction_depth: u16,
}

impl SimState {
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
        let gameplay = crate::GameplayState {
            video_options: crate::c_api::video_options::VideoOptions::for_family(
                profile.source_family,
            ),
            ..Default::default()
        };
        Ok(Self {
            boot_mode,
            catalog,
            modules: Default::default(),
            profile,
            widgets,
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
            pointer: Default::default(),
            clipboard: Default::default(),
            top_levels: Default::default(),
            show_sequence: 0,
            clamp_inset_access_input: Default::default(),
            construction_depth: 0,
            next_script: 1,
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
        Ok(Self {
            lua,
            state,
            hot_literals,
            global_slots,
        })
    }
    /// Documented functions that this VM has no implementation for.
    pub fn api_gaps(&mut self) -> Vec<String> {
        let state = self.lua.state_mut();
        let catalog = self.state.borrow().catalog.clone();
        let mut gaps = Vec::new();
        for (ns, names) in &catalog.namespaces {
            let table = state.get_global_val(ns);
            for name in names {
                let method = name.rsplit('.').next().unwrap_or(name);
                if !matches!(methods::table_get(state, table, method), Val::Function(_)) {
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
        s.widgets.clear_all_layout_rects();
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
    match state.get_global_val(name) {
        Val::Table(t) => Ok(t),
        Val::Nil => {
            let t = state.gc.alloc_table(Table::new());
            state.set_global_val(name, Val::Table(t))?;
            Ok(t)
        }
        _ => Err(runtime_error("expected namespace table")),
    }
}
