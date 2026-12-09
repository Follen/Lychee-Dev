// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/env.rs, GPL-3.0-only).
mod addon_message_prefixes;
mod addons;
pub mod animation;
pub(crate) mod animation_runtime;
mod bit;
mod date_and_time;
pub(crate) mod editbox_update;
mod encoding;
pub(crate) mod fonts;
pub mod frame;
pub mod global_slots;
pub mod globals;
pub mod hot_literals;
mod key_dispatch;
pub mod message_frame;
pub mod methods;
mod mouse;
mod security;
pub mod simple_html;
mod string_format;
mod string_util;
mod string_util_decimal;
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
    pub widgets: WidgetRegistry,
    pub templates: XmlTemplateStore,
    pub world: WorldState,
    pub clock: ManualClock,
    pub cvars: CVarStorage,
    pub saved_variables: SavedVariables,
    pub stubs: stub_api::StubApiRegistry,
    pub events: EventQueue,
    pub scripts: ScriptRegistry,
    pub coverage: CoverageSummary,
    pub source: Arc<dyn SourceLayer>,
    pub data_provider: Arc<dyn DataProvider>,
    pub text_measurer: Rc<dyn TextMeasurer>,
    pub intl_provider: Arc<dyn IntlProvider>,
    pub cache_policy: BytecodeCachePolicy,
    pub(crate) chunks: crate::loader::bytecode::BytecodePack,
    pub(crate) started: bool,
    pub addons: AddonCatalog,
    pub viewport: UiSize,
    pub(crate) addon_message_prefixes: addon_message_prefixes::AddonMessagePrefixes,
    pub ui_reload_requested: bool,
    /// Unix timestamp at virtual clock zero.
    pub epoch_seconds: i64,
    pub tooltips: std::collections::HashMap<u64, tooltip::TooltipData>,
    pub message_frames: std::collections::HashMap<u64, message_frame::MessageFrameData>,
    pub animation_groups: std::collections::BTreeMap<u64, animation::AnimGroupState>,
    pub anim_frame_to_group: std::collections::HashMap<u64, u64>,
    pub anim_frame_to_anim: std::collections::HashMap<u64, (u64, usize)>,
    pointer: mouse::PointerState,
    top_levels: std::collections::HashMap<u64, u64>,
    show_sequence: u64,
    pub(crate) active_drag_frame: Option<u64>,
    pub(crate) clamp_inset_access_input: crate::widget::ClampInsetAccessInput,
    pub(crate) next_script: i32,
    pub(crate) construction_depth: u16,
}

impl SimState {
    pub fn clock_elapsed(&self) -> std::time::Duration {
        std::time::Duration::from_micros(self.clock.now_us)
    }
    pub(crate) fn resolve_rect_if_dirty(&mut self, id: u64) {
        if let Some(f) = self.widgets.get_mut(id)
            && f.widget_type == crate::widget::WidgetType::FontString
        {
            crate::layout_v2::measure_font_string(f, self.text_measurer.as_ref());
        }
        let layout = crate::layout_v2::compute_frame_rect_cached(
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
        let mut world = WorldState::default();
        world
            .cvars
            .insert("textLocale".into(), profile.locale.clone());
        Ok(Self {
            profile,
            widgets,
            templates,
            world,
            clock: ManualClock::new(),
            cvars: Default::default(),
            saved_variables: Default::default(),
            stubs: Default::default(),
            events: EventQueue::new(),
            scripts: ScriptRegistry::new(),
            coverage: Default::default(),
            source,
            data_provider,
            text_measurer,
            intl_provider,
            cache_policy: BytecodeCachePolicy::Disabled,
            chunks: Default::default(),
            started: false,
            addons,
            viewport: UiSize {
                width: 1920.,
                height: 1080.,
            },
            addon_message_prefixes: Default::default(),
            epoch_seconds: 0,
            ui_reload_requested: false,
            tooltips: Default::default(),
            message_frames: Default::default(),
            animation_groups: Default::default(),
            anim_frame_to_group: Default::default(),
            anim_frame_to_anim: Default::default(),
            active_drag_frame: None,
            pointer: Default::default(),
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
        for name in [
            "debug",
            "dofile",
            "loadfile",
            "secretwrap",
            "secretunwrap",
            "settablesecurity",
        ] {
            lua.set_global_val(name, Val::Nil)?;
        }
        bit::register_all(&mut lua)?;
        string_format::patch_string_format(&mut lua)?;
        encoding::register_encoding_util_surface(lua.state_mut())?;
        addon_message_prefixes::register(lua.state_mut())?;
        string_util::register_c_string_util(lua.state_mut())?;
        date_and_time::register(lua.state_mut())?;
        string_util_decimal::register_escape_decimal_non_printables(lua.state_mut())?;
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
    pub fn exec(&mut self, source: &str) -> LuaResult<()> {
        self.lua.exec(source)
    }
    pub fn boot(&mut self) -> LuaResult<()> {
        crate::startup::boot(self.lua.state_mut())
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
    pub fn hit_test(&self, point: crate::UiPoint) -> Option<u64> {
        mouse::hit(&self.state.borrow(), point, |f| f.has_hit_grid_input())
    }
    pub fn dispatch_input(&mut self, event: &crate::HostInputEvent) -> LuaResult<bool> {
        let state = self.lua.state_mut();
        match mouse::dispatch(state, event)? {
            Some(handled) => Ok(handled),
            None => key_dispatch::dispatch(state, event),
        }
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
