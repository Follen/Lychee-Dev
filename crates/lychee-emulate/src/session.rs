use std::collections::{BTreeMap, BinaryHeap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{
    CancelHandle, Function, Lua, LuaApi, LuaApiMut, LuaResult, Table, Val, runtime_error,
};
use lychee_wow_lua::encoding::Document;
use lychee_wow_lua::toc::parse_toc;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::input::{HostInputEvent, MouseButton, hit_test_regions};
use crate::layout::{
    Anchor, AnchorPoint, ComputedFrame, DrawLayer, FrameNode, FrameStrata, build_frame_scene,
    char_to_byte_index, effective_alpha, effective_level, effective_scale, effective_strata,
    is_node_visible, solve_layout, wow_pixels_per_unit,
};
use crate::ports::{
    DataLookup, DataProvider, FallbackTextMeasurer, NullDataProvider, TextMeasureRequest,
    TextMeasurer,
};
use crate::profile::RuntimeProfile;
use crate::scene::{
    FontOutlineMode, FrameScene, HitRegion, TexAddressMode, UiBlendMode, UiPoint, UiRect,
};
use crate::world::{AdminAction, AuraRecord, CoverageSummary, ManualClock, UnitRecord, WorldState};
use crate::xml::{self, FrameChildElement, FrameElement, FrameXml, LayerElement, XmlElement};

const WOW_RUNTIME_LUA: &str = include_str!("wow_runtime.lua");
const DISPATCHER_REGISTRY_KEY: &str = "__lychee_emulate_dispatcher";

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

#[derive(Debug, Clone)]
struct LoadedAddonSpec {
    addon_dir: PathBuf,
    toc_override: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScheduledTimer {
    due_us: u64,
    seq: u64,
    timer_id: u64,
}

impl Ord for ScheduledTimer {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // Min-heap by (due_us, seq)
        other
            .due_us
            .cmp(&self.due_us)
            .then_with(|| other.seq.cmp(&self.seq))
    }
}

impl PartialOrd for ScheduledTimer {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

struct SessionCore {
    config: SessionConfig,
    generation: u64,
    revision: u64,
    clock: ManualClock,
    world: WorldState,
    logged_in: bool,
    next_id: u64,
    next_creation_seq: u64,
    ui_parent_id: u64,
    nodes: BTreeMap<u64, FrameNode>,
    layout_dirty: bool,
    computed: BTreeMap<u64, ComputedFrame>,
    timers: BinaryHeap<ScheduledTimer>,
    next_timer_seq: u64,
    event_trace: Vec<EventRecord>,
    next_event_seq: u64,
    prints: Vec<String>,
    lua_errors: Vec<String>,
    coverage: CoverageSummary,
    addon_metadata: BTreeMap<String, BTreeMap<String, String>>,
    addon_roots: BTreeMap<String, PathBuf>,
    loaded_addons: Vec<String>,
    loaded_specs: Vec<LoadedAddonSpec>,
    focused_editbox: Option<u64>,
    hovered_frame: Option<u64>,
    pressed_frame: Option<u64>,
    pressed_button: Option<MouseButton>,
    dragging_slider: Option<u64>,
    last_pointer: UiPoint,
    modifiers: [bool; 3], // shift, ctrl, alt
    data_provider: Arc<dyn DataProvider>,
    text_measurer: Arc<dyn TextMeasurer>,
}

impl SessionCore {
    fn new(
        config: SessionConfig,
        generation: u64,
        data_provider: Arc<dyn DataProvider>,
        text_measurer: Arc<dyn TextMeasurer>,
    ) -> Self {
        let mut world = WorldState::default();
        world
            .cvars
            .insert("uiScale".to_owned(), format!("{:.3}", config.ui_scale));
        world
            .cvars
            .insert("textLocale".to_owned(), config.profile.locale.clone());

        let mut nodes = BTreeMap::new();
        let ui_parent_id = 1;
        let ppu = wow_pixels_per_unit(config.viewport_height, config.ui_scale);
        let mut root = FrameNode::new(ui_parent_id, 1, "Frame", Some("UIParent".to_owned()), None);
        root.explicit_width = Some(config.viewport_width as f32 / ppu);
        root.explicit_height = Some(config.viewport_height as f32 / ppu);
        root.strata = FrameStrata::Medium;
        root.strata_explicit = true;
        root.frame_level = 0;
        root.frame_level_explicit = true;
        nodes.insert(ui_parent_id, root);

        Self {
            config,
            generation,
            revision: 0,
            clock: ManualClock::new(),
            world,
            logged_in: false,
            next_id: 2,
            next_creation_seq: 2,
            ui_parent_id,
            nodes,
            layout_dirty: true,
            computed: BTreeMap::new(),
            timers: BinaryHeap::new(),
            next_timer_seq: 1,
            event_trace: Vec::new(),
            next_event_seq: 1,
            prints: Vec::new(),
            lua_errors: Vec::new(),
            coverage: CoverageSummary::default(),
            addon_metadata: BTreeMap::new(),
            addon_roots: BTreeMap::new(),
            loaded_addons: Vec::new(),
            loaded_specs: Vec::new(),
            focused_editbox: None,
            hovered_frame: None,
            pressed_frame: None,
            pressed_button: None,
            dragging_slider: None,
            last_pointer: UiPoint { x: 0.0, y: 0.0 },
            modifiers: [false; 3],
            data_provider,
            text_measurer,
        }
    }

    fn ensure_layout(&mut self) {
        if !self.layout_dirty {
            return;
        }
        self.computed = solve_layout(
            &self.nodes,
            self.ui_parent_id,
            (self.config.viewport_width, self.config.viewport_height),
            self.config.ui_scale,
            self.config.profile.caps.pixel_util_snapping,
            self.text_measurer.as_ref(),
        );
        self.layout_dirty = false;
    }

    fn build_scene(&mut self) -> FrameScene {
        self.ensure_layout();
        let scene = build_frame_scene(
            self.generation,
            self.revision,
            (self.config.viewport_width, self.config.viewport_height),
            self.config.ui_scale,
            &self.nodes,
            &self.computed,
        );
        self.coverage.unsupported_3d_frames = scene.unsupported_3d.len();
        scene
    }

    fn alloc_frame(&mut self, widget_type: &str, name: Option<String>, parent: Option<u64>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let seq = self.next_creation_seq;
        self.next_creation_seq += 1;
        let node = FrameNode::new(id, seq, widget_type, name, parent);
        let is_region = node.is_region;
        self.nodes.insert(id, node);
        if let Some(pid) = parent
            && let Some(parent_node) = self.nodes.get_mut(&pid)
        {
            if is_region {
                parent_node.regions.push(id);
            } else {
                parent_node.children.push(id);
            }
        }
        self.layout_dirty = true;
        id
    }

    fn listeners_for_event(&self, event_name: &str) -> Vec<u64> {
        self.nodes
            .values()
            .filter(|n| {
                !n.is_region
                    && (n.registered_all_events
                        || n.registered_events.iter().any(|e| e == event_name))
            })
            .map(|n| n.id)
            .collect()
    }

    fn event_trace_hash(&self) -> String {
        let bytes = serde_json::to_vec(&self.event_trace).unwrap_or_default();
        blake3::hash(&bytes).to_hex().to_string()
    }
}

/// Self-contained deterministic WoW UI simulation session.
pub struct EmulateSession {
    lua: Lua,
    core: Arc<Mutex<SessionCore>>,
}

impl EmulateSession {
    pub fn new(
        config: SessionConfig,
        data_provider: Option<Arc<dyn DataProvider>>,
        text_measurer: Option<Arc<dyn TextMeasurer>>,
    ) -> Result<Self, SessionError> {
        Self::new_with_generation(config, 1, data_provider, text_measurer)
    }

    fn new_with_generation(
        config: SessionConfig,
        generation: u64,
        data_provider: Option<Arc<dyn DataProvider>>,
        text_measurer: Option<Arc<dyn TextMeasurer>>,
    ) -> Result<Self, SessionError> {
        let mut lua = Lua::new()?;
        if let Some(budget) = config.instruction_budget {
            lua.set_instruction_budget(Some(budget));
        }

        // Enable native table/secret-value support (`issecretvalue`, `canaccessvalue`)
        // while keeping low-level unwrap helpers off addon `_G`.
        lychee_lua_vm::table_security::register_table_security(&mut lua)?;
        lua.set_global_val("secretwrap", Val::Nil)?;
        lua.set_global_val("secretunwrap", Val::Nil)?;
        lua.set_global_val("A_Admin", Val::Nil)?;

        // Seed math.random deterministically for reproducible headless replay.
        lua.exec(&format!("math.randomseed({})", config.deterministic_seed))?;

        let provider = data_provider.unwrap_or_else(|| Arc::new(NullDataProvider));
        let measurer = text_measurer.unwrap_or_else(|| Arc::new(FallbackTextMeasurer));
        let core = Arc::new(Mutex::new(SessionCore::new(
            config,
            generation,
            provider,
            measurer,
        )));

        lua.state_mut().set_app_data(Arc::clone(&core));

        // Build private host bridge table (NEVER placed on `_G`).
        let host_table = build_host_bridge_table(&mut lua)?;
        let boot_fn = lua.load_bytes(WOW_RUNTIME_LUA.as_bytes(), "@lychee_emulate/wow_runtime.lua")?;
        let ret = lua.call_function_traced(&boot_fn, &[Val::Table(host_table.gc_ref())])?;
        let Some(dispatcher_val) = ret.into_iter().next() else {
            return Err(SessionError::InvalidState(
                "wow_runtime.lua did not return dispatcher table".to_owned(),
            ));
        };

        // Pin dispatcher table in Lua GC registry so it is never collected and invisible to `_G`.
        let reg = Table::from_gc_ref(lua.state().registry);
        let key = lua.create_string(DISPATCHER_REGISTRY_KEY.as_bytes());
        lua.table_raw_set(&reg, key, dispatcher_val)?;

        Ok(Self { lua, core })
    }

    pub fn cancel_handle(&self) -> CancelHandle {
        self.lua.cancel_handle()
    }

    /// Load a WoW addon directory using its `.toc` manifest (supports `.lua` and `.xml`).
    pub fn load_addon_dir(
        &mut self,
        addon_dir: &Path,
        toc_override: Option<&Path>,
    ) -> Result<LoadedAddonReport, SessionError> {
        let toc_path = if let Some(explicit) = toc_override {
            explicit.to_path_buf()
        } else {
            discover_toc_file(addon_dir)?
        };
        let toc_bytes = std::fs::read(&toc_path)?;
        let toc_doc = Document::new(toc_bytes);
        let parsed = parse_toc(&toc_doc);
        let addon_name = toc_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Addon")
            .to_owned();

        let mut meta = BTreeMap::new();
        for header in &parsed.headers {
            meta.insert(header.key.clone(), header.value.clone());
        }
        let base_dir = toc_path.parent().unwrap_or(addon_dir).to_path_buf();
        {
            let mut guard = self.core.lock().expect("session lock");
            guard.addon_metadata.insert(addon_name.clone(), meta);
            guard.addon_roots.insert(addon_name.clone(), base_dir.clone());
            if !guard.loaded_addons.contains(&addon_name) {
                guard.loaded_addons.push(addon_name.clone());
            }
            guard.loaded_specs.push(LoadedAddonSpec {
                addon_dir: addon_dir.to_path_buf(),
                toc_override: Some(toc_path.clone()),
            });
        }

        let ns_table = self.lua.create_table();
        let addon_name_val = self.lua.create_string(addon_name.as_bytes());
        let ns_val = Val::Table(ns_table.gc_ref());

        let base_dir = base_dir.as_path();
        let mut files_loaded = 0usize;
        let err_start = self.core.lock().expect("session lock").lua_errors.len();

        for load in &parsed.loads {
            let norm = load.path.replace('\\', "/");
            let full_path = base_dir.join(&norm);
            if !full_path.exists() {
                return Err(SessionError::Toc(format!(
                    "TOC entry not found: {}",
                    full_path.display()
                )));
            }
            let lower = norm.to_ascii_lowercase();
            if lower.ends_with(".lua") {
                let bytes = std::fs::read(&full_path)?;
                let chunk_name = format!("@{addon_name}/{norm}");
                self.reset_budget();
                let func = self.lua.load_bytes(&bytes, &chunk_name)?;
                self.lua
                    .call_function_traced(&func, &[addon_name_val, ns_val])?;
                files_loaded += 1;
            } else if lower.ends_with(".xml") {
                let xml_text = std::fs::read_to_string(&full_path)?;
                self.load_xml_fragment_with_context(
                    &xml_text,
                    Some(full_path.parent().unwrap_or(base_dir)),
                    Some((addon_name_val, ns_val)),
                )?;
                files_loaded += 1;
            }
        }

        self.bump_revision();
        let new_errors = {
            let guard = self.core.lock().expect("session lock");
            guard.lua_errors[err_start..].to_vec()
        };

        Ok(LoadedAddonReport {
            addon_name,
            toc_path: toc_path.display().to_string(),
            files_loaded,
            lua_errors: new_errors,
        })
    }

    /// Parse and instantiate an inline WoW FrameXML fragment (including nested `ScrollFrame` / `ScrollChild`).
    pub fn load_xml_fragment(&mut self, xml_source: &str) -> Result<(), SessionError> {
        self.load_xml_fragment_with_context(xml_source, None, None)?;
        self.bump_revision();
        Ok(())
    }

    fn load_xml_fragment_with_context(
        &mut self,
        xml_source: &str,
        base_dir: Option<&Path>,
        addon_args: Option<(Val, Val)>,
    ) -> Result<(), SessionError> {
        let ui = xml::parse_xml(xml_source).map_err(|e| SessionError::Xml(e.to_string()))?;
        let ui_parent = self.core.lock().expect("session lock").ui_parent_id;
        for elem in &ui.elements {
            match elem {
                XmlElement::Script(s) | XmlElement::ScriptLower(s) => {
                    if let Some(file) = &s.file
                        && let Some(dir) = base_dir
                    {
                        let p = dir.join(file.replace('\\', "/"));
                        if p.exists() {
                            let bytes = std::fs::read(&p)?;
                            let func = self.lua.load_bytes(&bytes, &format!("@{}", p.display()))?;
                            if let Some((a, b)) = addon_args {
                                self.lua.call_function_traced(&func, &[a, b])?;
                            } else {
                                self.lua.call_function_traced(&func, &[])?;
                            }
                        }
                    } else if let Some(inline) = &s.inline {
                        self.lua.exec(inline)?;
                    }
                }
                XmlElement::Include(inc) | XmlElement::IncludeLower(inc) => {
                    if let Some(dir) = base_dir {
                        let p = dir.join(inc.file.replace('\\', "/"));
                        if p.exists() {
                            let nested = std::fs::read_to_string(&p)?;
                            self.load_xml_fragment_with_context(
                                &nested,
                                p.parent(),
                                addon_args,
                            )?;
                        }
                    }
                }
                XmlElement::Frame(f) => {
                    self.instantiate_xml_frame("Frame", f, ui_parent)?;
                }
                XmlElement::Button(f) => {
                    self.instantiate_xml_frame("Button", f, ui_parent)?;
                }
                XmlElement::CheckButton(f) => {
                    self.instantiate_xml_frame("CheckButton", f, ui_parent)?;
                }
                XmlElement::EditBox(f) => {
                    self.instantiate_xml_frame("EditBox", f, ui_parent)?;
                }
                XmlElement::Slider(f) => {
                    self.instantiate_xml_frame("Slider", f, ui_parent)?;
                }
                XmlElement::ScrollFrame(f) => {
                    self.instantiate_xml_frame("ScrollFrame", f, ui_parent)?;
                }
                XmlElement::StatusBar(f) => {
                    self.instantiate_xml_frame("StatusBar", f, ui_parent)?;
                }
                XmlElement::Cooldown(f) => {
                    self.instantiate_xml_frame("Cooldown", f, ui_parent)?;
                }
                XmlElement::Model(f) => {
                    self.instantiate_xml_frame("Model", f, ui_parent)?;
                }
                XmlElement::PlayerModel(f) => {
                    self.instantiate_xml_frame("PlayerModel", f, ui_parent)?;
                }
                XmlElement::ModelScene(f) => {
                    self.instantiate_xml_frame("ModelScene", f, ui_parent)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn instantiate_xml_frame(
        &mut self,
        widget_type: &str,
        elem: &FrameXml,
        default_parent: u64,
    ) -> Result<u64, SessionError> {
        if elem.is_virtual == Some(true) {
            return Ok(0);
        }
        let parent_id = if let Some(parent_name) = &elem.parent {
            let guard = self.core.lock().expect("session lock");
            guard
                .nodes
                .values()
                .find(|n| n.name.as_deref() == Some(parent_name.as_str()))
                .map(|n| n.id)
                .unwrap_or(default_parent)
        } else {
            default_parent
        };

        let id = {
            let mut guard = self.core.lock().expect("session lock");
            let id = guard.alloc_frame(widget_type, elem.name.clone(), Some(parent_id));
            if let Some(node) = guard.nodes.get_mut(&id) {
                if let Some(hidden) = elem.hidden {
                    node.shown = !hidden;
                }
                if let Some(alpha) = elem.alpha {
                    node.alpha = alpha;
                }
                if let Some(scale) = elem.scale {
                    node.scale = scale;
                }
                if let Some(ref strata) = elem.frame_strata {
                    node.strata = FrameStrata::from_wow_token(strata);
                    node.strata_explicit = true;
                }
                if let Some(level) = elem.frame_level {
                    node.frame_level = level;
                    node.frame_level_explicit = true;
                }
                if let Some(clips) = elem.clip_children {
                    node.clips_children = clips;
                }
                if let Some(em) = elem.enable_mouse {
                    node.mouse_enabled = em;
                }
                if let Some(sz) = elem.size() {
                    let (w, h) = xml_size_dims(sz);
                    if let Some(w) = w {
                        node.explicit_width = Some(w);
                    }
                    if let Some(h) = h {
                        node.explicit_height = Some(h);
                    }
                }
                if elem.set_all_points == Some(true) {
                    node.anchors.push(Anchor {
                        point: AnchorPoint::TopLeft,
                        relative_to: Some(parent_id),
                        relative_point: AnchorPoint::TopLeft,
                        x: 0.0,
                        y: 0.0,
                    });
                    node.anchors.push(Anchor {
                        point: AnchorPoint::BottomRight,
                        relative_to: Some(parent_id),
                        relative_point: AnchorPoint::BottomRight,
                        x: 0.0,
                        y: 0.0,
                    });
                }
                if let Some(anchors) = elem.anchors() {
                    for a in &anchors.anchors {
                        let point = AnchorPoint::from_wow_token(a.point.as_deref().unwrap_or("CENTER"));
                        let rel_point = AnchorPoint::from_wow_token(
                            a.relative_point
                                .as_deref()
                                .or(a.point.as_deref())
                                .unwrap_or("CENTER"),
                        );
                        let (x, y) = xml_anchor_offset(a);
                        node.anchors.push(Anchor {
                            point,
                            relative_to: Some(parent_id),
                            relative_point: rel_point,
                            x,
                            y,
                        });
                    }
                }
            }
            guard.layout_dirty = true;
            id
        };

        // Wrap in Lua table so scripts and globals can address this frame.
        let wt_val = self.lua.create_string(widget_type.as_bytes());
        let name_val = match &elem.name {
            Some(n) => self.lua.create_string(n.as_bytes()),
            None => Val::Nil,
        };
        let _ = self.call_dispatcher("wrap_existing", &[Val::Num(id as f64), wt_val, name_val])?;

        // Instantiate child elements: Layers, Frames, ScrollChild.
        for child in &elem.children {
            match child {
                FrameChildElement::Layers(layers) => {
                    for layer in &layers.layers {
                        let draw_layer = DrawLayer::from_wow_token(
                            layer.level.as_deref().unwrap_or("ARTWORK"),
                        );
                        for reg in &layer.elements {
                            match reg {
                                LayerElement::Texture(tex) => {
                                    let _ = self.instantiate_xml_texture(tex, id, draw_layer)?;
                                }
                                LayerElement::FontString(fs) => {
                                    let _ = self.instantiate_xml_fontstring(fs, id, draw_layer)?;
                                }
                                _ => {}
                            }
                        }
                    }
                }
                FrameChildElement::Frames(frames) => {
                    for nested in &frames.elements {
                        self.instantiate_xml_frame_element(nested, id)?;
                    }
                }
                FrameChildElement::ScrollChild(sc) => {
                    for nested in &sc.children {
                        let cid = self.instantiate_xml_frame_element(nested, id)?;
                        if cid != 0 {
                            let mut guard = self.core.lock().expect("session lock");
                            if let Some(sf) = guard.nodes.get_mut(&id) {
                                sf.scroll_child = Some(cid);
                            }
                            guard.layout_dirty = true;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(id)
    }

    fn instantiate_xml_frame_element(
        &mut self,
        lf: &FrameElement,
        parent_id: u64,
    ) -> Result<u64, SessionError> {
        match lf {
            FrameElement::Frame(f) => self.instantiate_xml_frame("Frame", f, parent_id),
            FrameElement::Button(f) => self.instantiate_xml_frame("Button", f, parent_id),
            FrameElement::CheckButton(f) => {
                self.instantiate_xml_frame("CheckButton", f, parent_id)
            }
            FrameElement::EditBox(f) => self.instantiate_xml_frame("EditBox", f, parent_id),
            FrameElement::Slider(f) => self.instantiate_xml_frame("Slider", f, parent_id),
            FrameElement::ScrollFrame(f) => {
                self.instantiate_xml_frame("ScrollFrame", f, parent_id)
            }
            FrameElement::StatusBar(f) => {
                self.instantiate_xml_frame("StatusBar", f, parent_id)
            }
            FrameElement::Cooldown(f) => self.instantiate_xml_frame("Cooldown", f, parent_id),
            FrameElement::Model(f) => self.instantiate_xml_frame("Model", f, parent_id),
            FrameElement::PlayerModel(f) => {
                self.instantiate_xml_frame("PlayerModel", f, parent_id)
            }
            FrameElement::ModelScene(f) => {
                self.instantiate_xml_frame("ModelScene", f, parent_id)
            }
            _ => Ok(0),
        }
    }

    fn instantiate_xml_texture(
        &mut self,
        tex: &xml::TextureXml,
        parent_id: u64,
        draw_layer: DrawLayer,
    ) -> Result<u64, SessionError> {
        let id = {
            let mut guard = self.core.lock().expect("session lock");
            let id = guard.alloc_frame("Texture", tex.name.clone(), Some(parent_id));
            if let Some(node) = guard.nodes.get_mut(&id) {
                node.draw_layer = draw_layer;
                node.texture_path = tex.file.clone();
                node.atlas_name = tex.atlas.clone();
                if let Some(ref bm) = tex.alpha_mode {
                    node.blend_mode = UiBlendMode::from_wow_token(bm);
                }
                if let Some(sz) = &tex.size {
                    let (w, h) = xml_size_dims(sz);
                    if let Some(w) = w {
                        node.explicit_width = Some(w);
                    }
                    if let Some(h) = h {
                        node.explicit_height = Some(h);
                    }
                }
                if let Some(c) = &tex.color {
                    node.color_texture = Some([
                        c.r.unwrap_or(1.0),
                        c.g.unwrap_or(1.0),
                        c.b.unwrap_or(1.0),
                        c.a.unwrap_or(1.0),
                    ]);
                }
                if tex.set_all_points == Some(true) {
                    node.anchors.push(Anchor {
                        point: AnchorPoint::TopLeft,
                        relative_to: Some(parent_id),
                        relative_point: AnchorPoint::TopLeft,
                        x: 0.0,
                        y: 0.0,
                    });
                    node.anchors.push(Anchor {
                        point: AnchorPoint::BottomRight,
                        relative_to: Some(parent_id),
                        relative_point: AnchorPoint::BottomRight,
                        x: 0.0,
                        y: 0.0,
                    });
                }
                if let Some(anchors) = &tex.anchors {
                    for a in &anchors.anchors {
                        let point = AnchorPoint::from_wow_token(a.point.as_deref().unwrap_or("CENTER"));
                        let rel_point = AnchorPoint::from_wow_token(
                            a.relative_point
                                .as_deref()
                                .or(a.point.as_deref())
                                .unwrap_or("CENTER"),
                        );
                        let (x, y) = xml_anchor_offset(a);
                        node.anchors.push(Anchor {
                            point,
                            relative_to: Some(parent_id),
                            relative_point: rel_point,
                            x,
                            y,
                        });
                    }
                }
            }
            guard.layout_dirty = true;
            id
        };
        let wt_val = self.lua.create_string(b"Texture");
        let name_val = match &tex.name {
            Some(n) => self.lua.create_string(n.as_bytes()),
            None => Val::Nil,
        };
        let _ = self.call_dispatcher("wrap_existing", &[Val::Num(id as f64), wt_val, name_val])?;
        Ok(id)
    }

    fn instantiate_xml_fontstring(
        &mut self,
        fs: &xml::FontStringXml,
        parent_id: u64,
        draw_layer: DrawLayer,
    ) -> Result<u64, SessionError> {
        let id = {
            let mut guard = self.core.lock().expect("session lock");
            let id = guard.alloc_frame("FontString", fs.name.clone(), Some(parent_id));
            if let Some(node) = guard.nodes.get_mut(&id) {
                node.draw_layer = draw_layer;
                if let Some(ref t) = fs.text {
                    node.text = t.clone();
                }
                if let Some(sz) = fs.size.first() {
                    let (w, h) = xml_size_dims(sz);
                    if let Some(w) = w {
                        node.explicit_width = Some(w);
                    }
                    if let Some(h) = h {
                        node.explicit_height = Some(h);
                    }
                }
                if let Some(anchors) = &fs.anchors {
                    for a in &anchors.anchors {
                        let point = AnchorPoint::from_wow_token(a.point.as_deref().unwrap_or("CENTER"));
                        let rel_point = AnchorPoint::from_wow_token(
                            a.relative_point
                                .as_deref()
                                .or(a.point.as_deref())
                                .unwrap_or("CENTER"),
                        );
                        let (x, y) = xml_anchor_offset(a);
                        node.anchors.push(Anchor {
                            point,
                            relative_to: Some(parent_id),
                            relative_point: rel_point,
                            x,
                            y,
                        });
                    }
                }
            }
            guard.layout_dirty = true;
            id
        };
        let wt_val = self.lua.create_string(b"FontString");
        let name_val = match &fs.name {
            Some(n) => self.lua.create_string(n.as_bytes()),
            None => Val::Nil,
        };
        let _ = self.call_dispatcher("wrap_existing", &[Val::Num(id as f64), wt_val, name_val])?;
        Ok(id)
    }

    /// Fire WoW startup lifecycle events (`ADDON_LOADED`, `PLAYER_LOGIN`, `PLAYER_ENTERING_WORLD`).
    pub fn fire_startup_events(&mut self) -> Result<(), SessionError> {
        let addons = self.core.lock().expect("session lock").loaded_addons.clone();
        for addon in addons {
            self.fire_event("ADDON_LOADED", &[serde_json::Value::String(addon)])?;
        }
        self.core.lock().expect("session lock").logged_in = true;
        self.fire_event("PLAYER_LOGIN", &[])?;
        self.fire_event(
            "PLAYER_ENTERING_WORLD",
            &[
                serde_json::Value::Bool(true),
                serde_json::Value::Bool(false),
            ],
        )?;
        self.flush_due_timers()?;
        self.bump_revision();
        Ok(())
    }

    /// Apply a transaction batch of `AdminAction` operations atomically in order.
    pub fn apply_actions(&mut self, actions: &[AdminAction]) -> Result<ApplyReceipt, SessionError> {
        let trace_start = self.core.lock().expect("session lock").event_trace.len();
        let err_start = self.core.lock().expect("session lock").lua_errors.len();

        for action in actions {
            match action {
                AdminAction::SetUnitHealth { unit, current, max } => {
                    let max_changed = {
                        let mut guard = self.core.lock().expect("session lock");
                        let entry = guard.world.units.entry(unit.clone()).or_insert_with(|| {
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
                    self.fire_event(
                        "UNIT_HEALTH",
                        &[serde_json::Value::String(unit.clone())],
                    )?;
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
                    let max_changed = {
                        let mut guard = self.core.lock().expect("session lock");
                        let entry = guard.world.units.entry(unit.clone()).or_insert_with(|| {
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
                        let mut guard = self.core.lock().expect("session lock");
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
                    self.core.lock().expect("session lock").world.target_guid = unit_guid.clone();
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
                        let mut guard = self.core.lock().expect("session lock");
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
                    let mut guard = self.core.lock().expect("session lock");
                    guard.world.cvars.insert(name.clone(), value.clone());
                    if name == "uiScale"
                        && let Ok(parsed) = value.parse::<f32>()
                        && parsed > 0.1
                    {
                        guard.config.ui_scale = parsed;
                        let ppu = wow_pixels_per_unit(guard.config.viewport_height, parsed);
                        let w = guard.config.viewport_width as f32 / ppu;
                        let h = guard.config.viewport_height as f32 / ppu;
                        let root_id = guard.ui_parent_id;
                        if let Some(root) = guard.nodes.get_mut(&root_id) {
                            root.explicit_width = Some(w);
                            root.explicit_height = Some(h);
                        }
                        guard.layout_dirty = true;
                    }
                    drop(guard);
                    self.fire_event(
                        "CVAR_UPDATE",
                        &[
                            serde_json::Value::String(name.clone()),
                            serde_json::Value::String(value.clone()),
                        ],
                    )?;
                    if name == "uiScale" {
                        self.fire_event("UI_SCALE_CHANGED", &[])?;
                    }
                }
            }
        }

        self.bump_revision();
        let (generation, revision, world_hash, scene_hash, event_trace_hash, events_fired, lua_errors) = {
            let mut guard = self.core.lock().expect("session lock");
            let scene = guard.build_scene();
            (
                guard.generation,
                guard.revision,
                guard.world.deterministic_hash(),
                scene.deterministic_hash(),
                guard.event_trace_hash(),
                guard.event_trace.len().saturating_sub(trace_start),
                guard.lua_errors[err_start..].to_vec(),
            )
        };

        Ok(ApplyReceipt {
            generation,
            revision,
            world_hash,
            scene_hash,
            event_trace_hash,
            events_fired,
            lua_errors,
        })
    }

    /// Fire a WoW event to all registered listeners deterministically.
    pub fn fire_event(
        &mut self,
        event_name: &str,
        args: &[serde_json::Value],
    ) -> Result<(), SessionError> {
        let listeners = {
            let mut guard = self.core.lock().expect("session lock");
            let seq = guard.next_event_seq;
            guard.next_event_seq += 1;
            let time_us = guard.clock.now_us;
            guard.event_trace.push(EventRecord {
                seq,
                time_us,
                event: event_name.to_owned(),
                args: args.iter().map(json_arg_summary).collect(),
            });
            guard.listeners_for_event(event_name)
        };

        if listeners.is_empty() {
            return Ok(());
        }

        let ids_table = self.lua.create_table();
        for (idx, fid) in listeners.iter().enumerate() {
            self.lua
                .table_raw_set(&ids_table, Val::Num((idx + 1) as f64), Val::Num(*fid as f64))?;
        }
        let mut call_args = Vec::with_capacity(args.len() + 2);
        call_args.push(Val::Table(ids_table.gc_ref()));
        call_args.push(self.lua.create_string(event_name.as_bytes()));
        for a in args {
            call_args.push(json_to_lua_val(&mut self.lua, a)?);
        }
        self.reset_budget();
        let _ = self.call_dispatcher("dispatch_event", &call_args)?;
        Ok(())
    }

    /// Advance the virtual microsecond clock, flushing due `C_Timer` callbacks and firing `OnUpdate`.
    pub fn step_clock(&mut self, delta_us: u64) -> Result<(), SessionError> {
        {
            let mut guard = self.core.lock().expect("session lock");
            guard.clock.advance_us(delta_us);
        }
        self.flush_due_timers()?;
        let delta_sec = delta_us as f64 / 1_000_000.0;
        self.reset_budget();
        let _ = self.call_dispatcher("fire_on_update", &[Val::Num(delta_sec)])?;
        self.flush_due_timers()?;
        self.bump_revision();
        Ok(())
    }

    pub fn step_frames(&mut self, frames: u32) -> Result<(), SessionError> {
        let step_us = self.core.lock().expect("session lock").clock.frame_step_us;
        for _ in 0..frames {
            self.step_clock(step_us)?;
        }
        Ok(())
    }

    fn flush_due_timers(&mut self) -> Result<(), SessionError> {
        // Bounded to avoid infinite zero-delay timer loops inside a single step.
        for _ in 0..1024 {
            let next_due = {
                let mut guard = self.core.lock().expect("session lock");
                let now = guard.clock.now_us;
                if guard.timers.peek().is_some_and(|t| t.due_us <= now) {
                    guard.timers.pop()
                } else {
                    None
                }
            };
            let Some(timer) = next_due else {
                break;
            };
            self.reset_budget();
            let _ = self.call_dispatcher("fire_timer", &[Val::Num(timer.timer_id as f64)])?;
        }
        Ok(())
    }

    /// Dispatch a platform-neutral host input event (mouse, wheel, keyboard, IME, focus).
    pub fn dispatch_input(&mut self, input: HostInputEvent) -> Result<(), SessionError> {
        match input {
            HostInputEvent::MouseMove { x, y } => {
                self.handle_mouse_move(x, y)?;
            }
            HostInputEvent::MouseDown { button, x, y } => {
                self.handle_mouse_move(x, y)?;
                self.handle_mouse_down(button, x, y)?;
            }
            HostInputEvent::MouseUp { button, x, y } => {
                self.core.lock().expect("session lock").dragging_slider = None;
                self.handle_mouse_move(x, y)?;
                self.handle_mouse_up(button, x, y)?;
            }
            HostInputEvent::MouseClick { button, x, y } => {
                self.handle_mouse_move(x, y)?;
                self.handle_mouse_down(button, x, y)?;
                self.handle_mouse_up(button, x, y)?;
            }
            HostInputEvent::MouseWheel { delta, x, y } => {
                self.handle_mouse_wheel(delta, x, y)?;
            }
            HostInputEvent::KeyDown {
                key,
                shift,
                ctrl,
                alt,
            } => {
                self.handle_key_down(&key, shift, ctrl, alt)?;
            }
            HostInputEvent::KeyUp {
                key,
                shift,
                ctrl,
                alt,
            } => {
                let mut guard = self.core.lock().expect("session lock");
                guard.modifiers = [shift, ctrl, alt];
                let focused = guard.focused_editbox;
                drop(guard);
                if let Some(fid) = focused {
                    let k = self.lua.create_string(key.as_bytes());
                    self.invoke_script(fid, "OnKeyUp", &[k])?;
                }
            }
            HostInputEvent::CharInput { text } => {
                self.handle_char_input(&text)?;
            }
            HostInputEvent::ImePreedit { text, cursor } => {
                let mut guard = self.core.lock().expect("session lock");
                if let Some(fid) = guard.focused_editbox
                    && let Some(node) = guard.nodes.get_mut(&fid)
                {
                    node.preedit_text = text;
                    node.preedit_cursor = cursor;
                }
            }
            HostInputEvent::ImeCommit { text } => {
                let focused = {
                    let mut guard = self.core.lock().expect("session lock");
                    let fid = guard.focused_editbox;
                    if let Some(fid) = fid
                        && let Some(node) = guard.nodes.get_mut(&fid)
                    {
                        node.preedit_text.clear();
                        node.preedit_cursor = 0;
                    }
                    fid
                };
                if focused.is_some() {
                    self.handle_char_input(&text)?;
                }
            }
            HostInputEvent::ImeCancel => {
                let mut guard = self.core.lock().expect("session lock");
                if let Some(fid) = guard.focused_editbox
                    && let Some(node) = guard.nodes.get_mut(&fid)
                {
                    node.preedit_text.clear();
                    node.preedit_cursor = 0;
                }
            }
            HostInputEvent::FocusLost => {
                let (prev_focus, prev_hover) = {
                    let mut guard = self.core.lock().expect("session lock");
                    guard.dragging_slider = None;
                    guard.pressed_frame = None;
                    guard.pressed_button = None;
                    (guard.focused_editbox.take(), guard.hovered_frame.take())
                };
                if let Some(fid) = prev_focus {
                    self.invoke_script(fid, "OnEditFocusLost", &[])?;
                }
                if let Some(hid) = prev_hover {
                    self.invoke_script(hid, "OnLeave", &[])?;
                }
            }
        }
        self.flush_due_timers()?;
        self.bump_revision();
        Ok(())
    }

    fn handle_mouse_move(&mut self, x: f32, y: f32) -> Result<(), SessionError> {
        let (drag_slider, prev_hover, new_hover) = {
            let mut guard = self.core.lock().expect("session lock");
            guard.last_pointer = UiPoint { x, y };
            let scene = guard.build_scene();
            let top = hit_test_regions(&scene.hit_regions, UiPoint { x, y }, false)
                .first()
                .map(|r| r.frame_id);
            let prev = guard.hovered_frame;
            guard.hovered_frame = top;
            (guard.dragging_slider, prev, top)
        };

        if let Some(slider_id) = drag_slider {
            self.update_slider_from_pointer(slider_id, x, y)?;
        }

        if prev_hover != new_hover {
            if let Some(old_id) = prev_hover {
                self.invoke_script(old_id, "OnLeave", &[])?;
            }
            if let Some(new_id) = new_hover {
                self.invoke_script(new_id, "OnEnter", &[Val::Bool(false)])?;
            }
        }
        Ok(())
    }

    fn handle_mouse_down(&mut self, button: MouseButton, x: f32, y: f32) -> Result<(), SessionError> {
        let (target, target_type, target_enabled, prev_focus) = {
            let mut guard = self.core.lock().expect("session lock");
            let scene = guard.build_scene();
            let top = hit_test_regions(&scene.hit_regions, UiPoint { x, y }, false)
                .first()
                .map(|r| r.frame_id);
            guard.pressed_frame = top;
            guard.pressed_button = Some(button);
            let (wt, enabled) = top
                .and_then(|id| guard.nodes.get(&id))
                .map(|n| (n.widget_type.clone(), n.enabled))
                .unwrap_or_default();
            let prev_focus = guard.focused_editbox;
            if top.is_some() && wt == "Slider" && enabled && button == MouseButton::Left {
                guard.dragging_slider = top;
            }
            (top, wt, enabled, prev_focus)
        };

        // Focus transition for EditBox
        if target_type == "EditBox" && target_enabled {
            let tid = target.expect("target present");
            if prev_focus != Some(tid) {
                if let Some(old_fid) = prev_focus {
                    self.core.lock().expect("session lock").focused_editbox = None;
                    self.invoke_script(old_fid, "OnEditFocusLost", &[])?;
                }
                self.core.lock().expect("session lock").focused_editbox = Some(tid);
                self.invoke_script(tid, "OnEditFocusGained", &[])?;
            }
        } else if let Some(old_fid) = prev_focus {
            self.core.lock().expect("session lock").focused_editbox = None;
            self.invoke_script(old_fid, "OnEditFocusLost", &[])?;
        }

        if let Some(tid) = target {
            let btn = self.lua.create_string(button.wow_name().as_bytes());
            self.invoke_script(tid, "OnMouseDown", &[btn])?;
            if target_type == "Slider" && target_enabled && button == MouseButton::Left {
                self.update_slider_from_pointer(tid, x, y)?;
            }
        }
        Ok(())
    }

    fn handle_mouse_up(&mut self, button: MouseButton, x: f32, y: f32) -> Result<(), SessionError> {
        let (pressed, released_over, is_clickable_button) = {
            let mut guard = self.core.lock().expect("session lock");
            guard.dragging_slider = None;
            let pressed = guard.pressed_frame.take();
            let pressed_btn = guard.pressed_button.take();
            let scene = guard.build_scene();
            let top = hit_test_regions(&scene.hit_regions, UiPoint { x, y }, false)
                .first()
                .map(|r| r.frame_id);
            let clickable = pressed.is_some()
                && pressed == top
                && pressed_btn == Some(button)
                && pressed
                    .and_then(|id| guard.nodes.get(&id))
                    .is_some_and(|n| {
                        n.enabled && matches!(n.widget_type.as_str(), "Button" | "CheckButton")
                    });
            (pressed, top, clickable)
        };

        let btn = self.lua.create_string(button.wow_name().as_bytes());
        if let Some(pid) = pressed {
            self.invoke_script(pid, "OnMouseUp", &[btn, Val::Bool(pressed == released_over)])?;
        }
        if is_clickable_button
            && let Some(pid) = pressed
        {
            self.invoke_script(pid, "OnClick", &[btn, Val::Bool(false)])?;
        }
        Ok(())
    }

    fn handle_mouse_wheel(&mut self, delta: f32, x: f32, y: f32) -> Result<(), SessionError> {
        let target = {
            let mut guard = self.core.lock().expect("session lock");
            let scene = guard.build_scene();
            hit_test_regions(&scene.hit_regions, UiPoint { x, y }, true)
                .first()
                .map(|r| r.frame_id)
        };
        if let Some(tid) = target {
            self.invoke_script(tid, "OnMouseWheel", &[Val::Num(delta as f64)])?;
        }
        Ok(())
    }

    fn update_slider_from_pointer(&mut self, slider_id: u64, x: f32, y: f32) -> Result<(), SessionError> {
        let changed_value = {
            let mut guard = self.core.lock().expect("session lock");
            guard.ensure_layout();
            let rect = guard.computed.get(&slider_id).map(|c| c.screen_rect);
            if let (Some(rect), Some(node)) = (rect, guard.nodes.get_mut(&slider_id)) {
                let t = if node.orientation.eq_ignore_ascii_case("VERTICAL") {
                    if rect.height > 0.0 {
                        ((y - rect.y) / rect.height).clamp(0.0, 1.0)
                    } else {
                        0.0
                    }
                } else if rect.width > 0.0 {
                    ((x - rect.x) / rect.width).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let mut v = node.min_value + (node.max_value - node.min_value) * t;
                if node.obey_step_on_drag && node.value_step > 0.0 {
                    v = ((v - node.min_value) / node.value_step).round() * node.value_step
                        + node.min_value;
                }
                v = v.clamp(node.min_value, node.max_value);
                if (v - node.value).abs() > f32::EPSILON {
                    node.value = v;
                    Some(v)
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some(new_val) = changed_value {
            self.invoke_script(
                slider_id,
                "OnValueChanged",
                &[Val::Num(new_val as f64), Val::Bool(true)],
            )?;
        }
        Ok(())
    }

    fn handle_char_input(&mut self, text: &str) -> Result<(), SessionError> {
        let focused = {
            let mut guard = self.core.lock().expect("session lock");
            let Some(fid) = guard.focused_editbox else {
                return Ok(());
            };
            if let Some(node) = guard.nodes.get_mut(&fid) {
                if !node.enabled {
                    return Ok(());
                }
                let byte_idx = char_to_byte_index(&node.text, node.cursor_position);
                node.text.insert_str(byte_idx, text);
                node.cursor_position += text.chars().count();
                guard.layout_dirty = true;
            }
            fid
        };
        self.invoke_script(focused, "OnTextChanged", &[Val::Bool(true)])?;
        Ok(())
    }

    fn handle_key_down(
        &mut self,
        key: &str,
        shift: bool,
        ctrl: bool,
        alt: bool,
    ) -> Result<(), SessionError> {
        let focused = {
            let mut guard = self.core.lock().expect("session lock");
            guard.modifiers = [shift, ctrl, alt];
            guard.focused_editbox
        };
        let Some(fid) = focused else {
            return Ok(());
        };

        let upper = key.to_ascii_uppercase();
        match upper.as_str() {
            "BACKSPACE" => {
                let changed = {
                    let mut guard = self.core.lock().expect("session lock");
                    if let Some(node) = guard.nodes.get_mut(&fid)
                        && node.enabled
                        && node.cursor_position > 0
                    {
                        let end = char_to_byte_index(&node.text, node.cursor_position);
                        let start = char_to_byte_index(&node.text, node.cursor_position - 1);
                        node.text.drain(start..end);
                        node.cursor_position -= 1;
                        guard.layout_dirty = true;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    self.invoke_script(fid, "OnTextChanged", &[Val::Bool(true)])?;
                }
            }
            "DELETE" => {
                let changed = {
                    let mut guard = self.core.lock().expect("session lock");
                    if let Some(node) = guard.nodes.get_mut(&fid)
                        && node.enabled
                    {
                        let char_len = node.text.chars().count();
                        if node.cursor_position < char_len {
                            let start = char_to_byte_index(&node.text, node.cursor_position);
                            let end = char_to_byte_index(&node.text, node.cursor_position + 1);
                            node.text.drain(start..end);
                            guard.layout_dirty = true;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if changed {
                    self.invoke_script(fid, "OnTextChanged", &[Val::Bool(true)])?;
                }
            }
            "ENTER" | "RETURN" => {
                self.invoke_script(fid, "OnEnterPressed", &[])?;
            }
            "ESCAPE" | "ESC" => {
                self.invoke_script(fid, "OnEscapePressed", &[])?;
            }
            "UP" | "DOWN" | "LEFT" | "RIGHT" => {
                {
                    let mut guard = self.core.lock().expect("session lock");
                    if let Some(node) = guard.nodes.get_mut(&fid) {
                        let len = node.text.chars().count();
                        if upper == "LEFT" {
                            node.cursor_position = node.cursor_position.saturating_sub(1);
                        } else if upper == "RIGHT" {
                            node.cursor_position = (node.cursor_position + 1).min(len);
                        }
                    }
                }
                let k = self.lua.create_string(upper.as_bytes());
                self.invoke_script(fid, "OnArrowPressed", &[k])?;
            }
            _ => {
                let k = self.lua.create_string(upper.as_bytes());
                self.invoke_script(fid, "OnKeyDown", &[k])?;
            }
        }
        Ok(())
    }

    pub fn run_slash_command(&mut self, command: &str, args: &str) -> Result<bool, SessionError> {
        let cmd_val = self.lua.create_string(command.as_bytes());
        let args_val = self.lua.create_string(args.as_bytes());
        self.reset_budget();
        let ret = self.call_dispatcher("run_slash", &[cmd_val, args_val])?;
        self.flush_due_timers()?;
        self.bump_revision();
        Ok(matches!(ret.first(), Some(Val::Bool(true))))
    }

    /// Pre-validate Lua syntax without executing or mutating session state.
    pub fn check_lua_syntax(&mut self, code: &str) -> Result<(), SessionError> {
        let _ = self
            .lua
            .load_bytes(format!("return {code}").as_bytes(), "=(eval)")
            .or_else(|_| self.lua.load_bytes(code.as_bytes(), "=(eval)"))?;
        Ok(())
    }

    /// Evaluate Lua code in addon `_G` (strictly NO `A_Admin`).
    pub fn eval_addon_lua(&mut self, code: &str) -> Result<String, SessionError> {
        self.reset_budget();
        let func = self
            .lua
            .load_bytes(format!("return {code}").as_bytes(), "=(eval)")
            .or_else(|_| self.lua.load_bytes(code.as_bytes(), "=(eval)"))?;
        let vals = self.lua.call_function_traced(&func, &[])?;
        self.flush_due_timers()?;
        self.bump_revision();
        Ok(format_lua_vals(&self.lua, &vals))
    }

    /// Execute a read-only diagnostic Lua expression (e.g. checking `UnitHealth("player")`).
    pub fn probe_restricted_lua(&mut self, code: &str) -> Result<String, SessionError> {
        self.reset_budget();
        let func = self
            .lua
            .load_bytes(format!("return {code}").as_bytes(), "=(probe)")
            .or_else(|_| self.lua.load_bytes(code.as_bytes(), "=(probe)"))?;
        let vals = self.lua.call_function_traced(&func, &[])?;
        Ok(format_lua_vals(&self.lua, &vals))
    }

    /// Build a fresh reloaded candidate session in `generation + 1` without mutating `self`.
    pub fn build_reload_candidate(&self) -> Result<Self, SessionError> {
        let (config, next_gen, specs, provider, measurer, prev_rev) = {
            let guard = self.core.lock().expect("session lock");
            (
                guard.config.clone(),
                guard.generation + 1,
                guard.loaded_specs.clone(),
                Arc::clone(&guard.data_provider),
                Arc::clone(&guard.text_measurer),
                guard.revision,
            )
        };

        let mut candidate =
            Self::new_with_generation(config, next_gen, Some(provider), Some(measurer))?;
        for spec in &specs {
            let report = candidate.load_addon_dir(&spec.addon_dir, spec.toc_override.as_deref())?;
            if !report.lua_errors.is_empty() {
                return Err(SessionError::Lua(report.lua_errors.join("; ")));
            }
        }
        candidate.fire_startup_events()?;
        let cand_errors = candidate.lua_errors();
        if !cand_errors.is_empty() {
            return Err(SessionError::Lua(cand_errors.join("; ")));
        }
        candidate.core.lock().expect("session lock").revision = prev_rev + 1;
        Ok(candidate)
    }

    /// Atomic hot reload matching `formal/EmulateSession.tla::HotReloadAtomicSwap`.
    /// Builds a fresh candidate VM in `generation + 1`, reloads all addons and startup events;
    /// swaps `self` ONLY when the candidate succeeds with zero load errors.
    pub fn reload_atomic(&mut self) -> Result<u64, SessionError> {
        let candidate = self.build_reload_candidate()?;
        let next_gen = candidate.core.lock().expect("session lock").generation;
        *self = candidate;
        Ok(next_gen)
    }

    pub fn snapshot_scene(&self) -> FrameScene {
        self.core.lock().expect("session lock").build_scene()
    }

    pub fn frames_summary(&self) -> Vec<FrameSummary> {
        let mut guard = self.core.lock().expect("session lock");
        guard.ensure_layout();
        guard
            .nodes
            .values()
            .map(|n| node_to_summary(n, &guard.computed))
            .collect()
    }

    pub fn frame_by_id_or_name(&self, query: &str) -> Option<FrameSummary> {
        let mut guard = self.core.lock().expect("session lock");
        guard.ensure_layout();
        if let Ok(id) = query.parse::<u64>() {
            return guard
                .nodes
                .get(&id)
                .map(|n| node_to_summary(n, &guard.computed));
        }
        guard
            .nodes
            .values()
            .find(|n| n.name.as_deref() == Some(query))
            .map(|n| node_to_summary(n, &guard.computed))
    }

    pub fn inspect_point(&self, x: f32, y: f32) -> Vec<HitRegion> {
        let scene = self.snapshot_scene();
        hit_test_regions(&scene.hit_regions, UiPoint { x, y }, false)
            .into_iter()
            .cloned()
            .collect()
    }

    pub fn status(&self) -> SessionStatus {
        let mut guard = self.core.lock().expect("session lock");
        let scene = guard.build_scene();
        SessionStatus {
            generation: guard.generation,
            revision: guard.revision,
            profile: guard.config.profile.clone(),
            viewport: (guard.config.viewport_width, guard.config.viewport_height),
            ui_scale: guard.config.ui_scale,
            clock_us: guard.clock.now_us,
            frame_count: guard.nodes.len(),
            loaded_addons: guard.loaded_addons.clone(),
            focused_editbox: guard.focused_editbox,
            hovered_frame: guard.hovered_frame,
            lua_error_count: guard.lua_errors.len(),
            world_hash: guard.world.deterministic_hash(),
            scene_hash: scene.deterministic_hash(),
            event_trace_hash: guard.event_trace_hash(),
        }
    }

    pub fn world_state(&self) -> WorldState {
        self.core.lock().expect("session lock").world.clone()
    }

    pub fn event_trace(&self) -> Vec<EventRecord> {
        self.core.lock().expect("session lock").event_trace.clone()
    }

    pub fn event_trace_hash(&self) -> String {
        self.core.lock().expect("session lock").event_trace_hash()
    }

    pub fn coverage(&self) -> CoverageSummary {
        let mut guard = self.core.lock().expect("session lock");
        let _ = guard.build_scene();
        guard.coverage.clone()
    }

    pub fn lua_errors(&self) -> Vec<String> {
        self.core.lock().expect("session lock").lua_errors.clone()
    }

    pub fn prints(&self) -> Vec<String> {
        self.core.lock().expect("session lock").prints.clone()
    }

    pub fn addon_roots(&self) -> BTreeMap<String, PathBuf> {
        self.core.lock().expect("session lock").addon_roots.clone()
    }

    fn reset_budget(&mut self) {
        self.lua.reset_instruction_count();
    }

    fn bump_revision(&self) {
        self.core.lock().expect("session lock").revision += 1;
    }

    fn invoke_script(
        &mut self,
        frame_id: u64,
        handler_name: &str,
        extra_args: &[Val],
    ) -> Result<(), SessionError> {
        let mut args = Vec::with_capacity(extra_args.len() + 2);
        args.push(Val::Num(frame_id as f64));
        args.push(self.lua.create_string(handler_name.as_bytes()));
        args.extend_from_slice(extra_args);
        self.reset_budget();
        let _ = self.call_dispatcher("invoke_script", &args)?;
        Ok(())
    }

    fn call_dispatcher(&mut self, method: &str, args: &[Val]) -> Result<Vec<Val>, SessionError> {
        let reg = Table::from_gc_ref(self.lua.state().registry);
        let reg_key = self.lua.create_string(DISPATCHER_REGISTRY_KEY.as_bytes());
        let Val::Table(disp_ref) = self.lua.table_raw_get(&reg, reg_key)? else {
            return Err(SessionError::InvalidState(
                "dispatcher missing from registry".to_owned(),
            ));
        };
        let disp_table = Table::from_gc_ref(disp_ref);
        let m_key = self.lua.create_string(method.as_bytes());
        let Val::Function(fn_ref) = self.lua.table_raw_get(&disp_table, m_key)? else {
            return Err(SessionError::InvalidState(format!(
                "dispatcher method `{method}` missing"
            )));
        };
        let res = self
            .lua
            .call_function_traced(&Function::from_gc_ref(fn_ref), args)?;
        Ok(res)
    }
}

fn xml_size_dims(sz: &xml::SizeXml) -> (Option<f32>, Option<f32>) {
    let w = sz.x.or_else(|| sz.abs_dimension.as_ref().and_then(|d| d.x));
    let h = sz.y.or_else(|| sz.abs_dimension.as_ref().and_then(|d| d.y));
    (w, h)
}

fn xml_anchor_offset(a: &xml::AnchorXml) -> (f32, f32) {
    let x = a
        .x
        .or_else(|| {
            a.offset
                .as_ref()
                .and_then(|o| o.x.or_else(|| o.abs_dimension.as_ref().and_then(|d| d.x)))
        })
        .unwrap_or(0.0);
    let y = a
        .y
        .or_else(|| {
            a.offset
                .as_ref()
                .and_then(|o| o.y.or_else(|| o.abs_dimension.as_ref().and_then(|d| d.y)))
        })
        .unwrap_or(0.0);
    (x, y)
}

fn node_to_summary(n: &FrameNode, computed: &BTreeMap<u64, ComputedFrame>) -> FrameSummary {
    let cf = computed.get(&n.id);
    FrameSummary {
        frame_id: n.id,
        name: n.name.clone(),
        widget_type: n.widget_type.clone(),
        parent_id: n.parent,
        shown: n.shown,
        visible: cf.is_some_and(|c| c.visible),
        strata: cf
            .map(|c| c.effective_strata.wow_name().to_owned())
            .unwrap_or_else(|| n.strata.wow_name().to_owned()),
        frame_level: cf.map(|c| c.effective_level).unwrap_or(n.frame_level),
        clips_children: n.clips_children,
        rect: cf.map(|c| c.screen_rect).unwrap_or_default(),
        scissor_rect: cf.map(|c| c.scissor_rect).unwrap_or([0, 0, 0, 0]),
        text: if matches!(n.widget_type.as_str(), "FontString" | "EditBox") {
            Some(n.text.clone())
        } else {
            None
        },
        value: if matches!(n.widget_type.as_str(), "Slider" | "StatusBar") {
            Some(n.value)
        } else {
            None
        },
        vertical_scroll: if n.widget_type == "ScrollFrame" {
            Some(n.vertical_scroll)
        } else {
            None
        },
        mouse_enabled: n.mouse_enabled,
        mouse_wheel_enabled: n.mouse_wheel_enabled,
    }
}

fn discover_toc_file(addon_dir: &Path) -> Result<PathBuf, SessionError> {
    if addon_dir.is_file() {
        return Ok(addon_dir.to_path_buf());
    }
    let dir_name = addon_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let direct = addon_dir.join(format!("{dir_name}.toc"));
    if direct.exists() {
        return Ok(direct);
    }
    let mut tocs = Vec::new();
    for entry in std::fs::read_dir(addon_dir)? {
        let path = entry?.path();
        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("toc"))
        {
            tocs.push(path);
        }
    }
    tocs.sort();
    tocs.into_iter().next().ok_or_else(|| {
        SessionError::Toc(format!("no .toc manifest found in {}", addon_dir.display()))
    })
}

fn json_arg_summary(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn json_to_lua_val(lua: &mut Lua, v: &serde_json::Value) -> LuaResult<Val> {
    Ok(match v {
        serde_json::Value::Null => Val::Nil,
        serde_json::Value::Bool(b) => Val::Bool(*b),
        serde_json::Value::Number(n) => Val::Num(n.as_f64().unwrap_or(0.0)),
        serde_json::Value::String(s) => lua.create_string(s.as_bytes()),
        serde_json::Value::Array(items) => {
            let t = lua.create_table();
            for (i, item) in items.iter().enumerate() {
                let lv = json_to_lua_val(lua, item)?;
                lua.table_raw_set(&t, Val::Num((i + 1) as f64), lv)?;
            }
            Val::Table(t.gc_ref())
        }
        serde_json::Value::Object(map) => {
            let t = lua.create_table();
            for (k, item) in map {
                let lk = lua.create_string(k.as_bytes());
                let lv = json_to_lua_val(lua, item)?;
                lua.table_raw_set(&t, lk, lv)?;
            }
            Val::Table(t.gc_ref())
        }
    })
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

// ---------------------------------------------------------------------------
// Private Rust host bridge helpers
// ---------------------------------------------------------------------------

fn core_arc(state: &LuaState) -> LuaResult<Arc<Mutex<SessionCore>>> {
    state
        .app_data::<Arc<Mutex<SessionCore>>>()
        .cloned()
        .ok_or_else(|| runtime_error("SessionCore missing from Lua app_data"))
}

fn arg_val(state: &LuaState, index_1: usize) -> Val {
    let slot = state.base + index_1 - 1;
    if slot < state.top {
        state.stack_get(slot)
    } else {
        Val::Nil
    }
}

fn arg_u64(state: &LuaState, index_1: usize) -> LuaResult<u64> {
    match arg_val(state, index_1) {
        Val::Num(n) if n >= 0.0 => Ok(n as u64),
        _ => Err(runtime_error("expected numeric frame id")),
    }
}

fn arg_opt_u64(state: &LuaState, index_1: usize) -> Option<u64> {
    match arg_val(state, index_1) {
        Val::Num(n) if n >= 0.0 => Some(n as u64),
        _ => None,
    }
}

fn arg_f32(state: &LuaState, index_1: usize, default: f32) -> f32 {
    match arg_val(state, index_1) {
        Val::Num(n) => n as f32,
        _ => default,
    }
}

fn arg_bool(state: &LuaState, index_1: usize) -> bool {
    matches!(arg_val(state, index_1), Val::Bool(true))
}

fn arg_opt_str(state: &LuaState, index_1: usize) -> Option<String> {
    match arg_val(state, index_1) {
        Val::Str(r) => state
            .gc
            .string_arena
            .get(r)
            .map(|s| String::from_utf8_lossy(s.data()).into_owned()),
        _ => None,
    }
}

fn push_vals(state: &mut LuaState, vals: &[Val]) -> LuaResult<u32> {
    let base = state.base;
    state.ensure_stack(base + vals.len());
    for (i, &v) in vals.iter().enumerate() {
        state.stack_set(base + i, v);
    }
    state.top = base + vals.len();
    Ok(vals.len() as u32)
}

fn intern_str(state: &mut LuaState, s: &str) -> Val {
    Val::Str(state.gc.intern_string(s.as_bytes()))
}

fn build_host_bridge_table(lua: &mut Lua) -> LuaResult<Table> {
    let host = lua.create_table();

    lua.table_set_function(&host, "get_uiparent_id", |state| {
        let core = core_arc(state)?;
        let id = core.lock().expect("lock").ui_parent_id;
        push_vals(state, &[Val::Num(id as f64)])
    })?;

    lua.table_set_function(&host, "create_frame", |state| {
        let wt = arg_opt_str(state, 1).unwrap_or_else(|| "Frame".to_owned());
        let name = arg_opt_str(state, 2);
        let parent = arg_opt_u64(state, 3);
        let core = core_arc(state)?;
        let id = {
            let mut g = core.lock().expect("lock");
            g.coverage.emulated_apis_called += 1;
            g.alloc_frame(&wt, name, parent)
        };
        push_vals(state, &[Val::Num(id as f64)])
    })?;

    lua.table_set_function(&host, "create_region", |state| {
        let parent = arg_u64(state, 1)?;
        let wt = arg_opt_str(state, 2).unwrap_or_else(|| "Texture".to_owned());
        let name = arg_opt_str(state, 3);
        let layer = arg_opt_str(state, 4).unwrap_or_else(|| "ARTWORK".to_owned());
        let sublevel = arg_f32(state, 5, 0.0) as i8;
        let core = core_arc(state)?;
        let id = {
            let mut g = core.lock().expect("lock");
            g.coverage.emulated_apis_called += 1;
            let id = g.alloc_frame(&wt, name, Some(parent));
            if let Some(n) = g.nodes.get_mut(&id) {
                n.draw_layer = DrawLayer::from_wow_token(&layer);
                n.draw_sublevel = sublevel;
            }
            id
        };
        push_vals(state, &[Val::Num(id as f64)])
    })?;

    lua.table_set_function(&host, "get_widget_type", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let wt = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .map(|n| n.widget_type.clone())
            .unwrap_or_else(|| "Frame".to_owned());
        let v = intern_str(state, &wt);
        push_vals(state, &[v])
    })?;

    lua.table_set_function(&host, "get_name", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let name = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .and_then(|n| n.name.clone());
        let v = match name {
            Some(s) => intern_str(state, &s),
            None => Val::Nil,
        };
        push_vals(state, &[v])
    })?;

    lua.table_set_function(&host, "get_parent", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let pid = core.lock().expect("lock").nodes.get(&id).and_then(|n| n.parent);
        let v = pid.map(|p| Val::Num(p as f64)).unwrap_or(Val::Nil);
        push_vals(state, &[v])
    })?;

    lua.table_set_function(&host, "set_parent", |state| {
        let id = arg_u64(state, 1)?;
        let new_parent = arg_opt_u64(state, 2);
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        let (old_parent, is_region) = match g.nodes.get(&id) {
            Some(n) => (n.parent, n.is_region),
            None => return Ok(0),
        };
        if let Some(op) = old_parent
            && let Some(pn) = g.nodes.get_mut(&op)
        {
            if is_region {
                pn.regions.retain(|&r| r != id);
            } else {
                pn.children.retain(|&c| c != id);
            }
        }
        if let Some(n) = g.nodes.get_mut(&id) {
            n.parent = new_parent;
        }
        if let Some(np) = new_parent
            && let Some(pn) = g.nodes.get_mut(&np)
        {
            if is_region {
                pn.regions.push(id);
            } else {
                pn.children.push(id);
            }
        }
        g.layout_dirty = true;
        Ok(0)
    })?;

    lua.table_set_function(&host, "is_shown", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let s = core.lock().expect("lock").nodes.get(&id).is_some_and(|n| n.shown);
        push_vals(state, &[Val::Bool(s)])
    })?;

    lua.table_set_function(&host, "set_shown", |state| {
        let id = arg_u64(state, 1)?;
        let shown = arg_bool(state, 2);
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.shown = shown;
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "is_visible", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let g = core.lock().expect("lock");
        push_vals(state, &[Val::Bool(is_node_visible(&g.nodes, id))])
    })?;

    lua.table_set_function(&host, "set_alpha", |state| {
        let id = arg_u64(state, 1)?;
        let a = arg_f32(state, 2, 1.0).clamp(0.0, 1.0);
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.alpha = a;
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_alpha", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let a = core.lock().expect("lock").nodes.get(&id).map(|n| n.alpha).unwrap_or(1.0);
        push_vals(state, &[Val::Num(a as f64)])
    })?;

    lua.table_set_function(&host, "get_effective_alpha", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let g = core.lock().expect("lock");
        push_vals(state, &[Val::Num(effective_alpha(&g.nodes, id) as f64)])
    })?;

    lua.table_set_function(&host, "set_scale", |state| {
        let id = arg_u64(state, 1)?;
        let s = arg_f32(state, 2, 1.0).max(0.05);
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.scale = s;
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_scale", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let s = core.lock().expect("lock").nodes.get(&id).map(|n| n.scale).unwrap_or(1.0);
        push_vals(state, &[Val::Num(s as f64)])
    })?;

    lua.table_set_function(&host, "get_effective_scale", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let g = core.lock().expect("lock");
        push_vals(
            state,
            &[Val::Num(effective_scale(&g.nodes, id, g.config.ui_scale) as f64)],
        )
    })?;

    lua.table_set_function(&host, "clear_all_points", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.anchors.clear();
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_point", |state| {
        let id = arg_u64(state, 1)?;
        let point = AnchorPoint::from_wow_token(&arg_opt_str(state, 2).unwrap_or_default());
        let rel_to = arg_opt_u64(state, 3);
        let rel_point = AnchorPoint::from_wow_token(&arg_opt_str(state, 4).unwrap_or_default());
        let x = arg_f32(state, 5, 0.0);
        let y = arg_f32(state, 6, 0.0);
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.anchors.retain(|a| a.point != point);
            n.anchors.push(Anchor {
                point,
                relative_to: rel_to,
                relative_point: rel_point,
                x,
                y,
            });
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_num_points", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let n = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .map(|n| n.anchors.len())
            .unwrap_or(0);
        push_vals(state, &[Val::Num(n as f64)])
    })?;

    lua.table_set_function(&host, "set_size", |state| {
        let id = arg_u64(state, 1)?;
        let w = arg_f32(state, 2, 0.0).max(0.0);
        let h = arg_f32(state, 3, 0.0).max(0.0);
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.explicit_width = Some(w);
            n.explicit_height = Some(h);
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_width", |state| {
        let id = arg_u64(state, 1)?;
        let w = arg_f32(state, 2, 0.0).max(0.0);
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.explicit_width = Some(w);
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_height", |state| {
        let id = arg_u64(state, 1)?;
        let h = arg_f32(state, 2, 0.0).max(0.0);
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.explicit_height = Some(h);
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_size", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        g.ensure_layout();
        let (w, h) = g
            .computed
            .get(&id)
            .map(|c| (c.wow_rect.width, c.wow_rect.height))
            .unwrap_or((0.0, 0.0));
        push_vals(state, &[Val::Num(w as f64), Val::Num(h as f64)])
    })?;

    lua.table_set_function(&host, "get_rect", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        g.ensure_layout();
        let r = g.computed.get(&id).map(|c| c.wow_rect).unwrap_or_default();
        push_vals(
            state,
            &[
                Val::Num(r.left as f64),
                Val::Num(r.bottom as f64),
                Val::Num(r.width as f64),
                Val::Num(r.height as f64),
            ],
        )
    })?;

    lua.table_set_function(&host, "set_frame_strata", |state| {
        let id = arg_u64(state, 1)?;
        let s = FrameStrata::from_wow_token(&arg_opt_str(state, 2).unwrap_or_default());
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.strata = s;
            n.strata_explicit = true;
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_frame_strata", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let s = {
            let g = core.lock().expect("lock");
            effective_strata(&g.nodes, id).wow_name()
        };
        let v = intern_str(state, s);
        push_vals(state, &[v])
    })?;

    lua.table_set_function(&host, "set_frame_level", |state| {
        let id = arg_u64(state, 1)?;
        let lvl = arg_f32(state, 2, 1.0) as i32;
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.frame_level = lvl;
            n.frame_level_explicit = true;
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_frame_level", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let lvl = {
            let g = core.lock().expect("lock");
            effective_level(&g.nodes, id)
        };
        push_vals(state, &[Val::Num(lvl as f64)])
    })?;

    lua.table_set_function(&host, "set_draw_layer", |state| {
        let id = arg_u64(state, 1)?;
        let layer = DrawLayer::from_wow_token(&arg_opt_str(state, 2).unwrap_or_default());
        let sub = arg_f32(state, 3, 0.0) as i8;
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.draw_layer = layer;
            n.draw_sublevel = sub;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_draw_layer", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let (layer, sub) = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .map(|n| (n.draw_layer.wow_name(), n.draw_sublevel))
            .unwrap_or(("ARTWORK", 0));
        let v = intern_str(state, layer);
        push_vals(state, &[v, Val::Num(sub as f64)])
    })?;

    lua.table_set_function(&host, "set_clips_children", |state| {
        let id = arg_u64(state, 1)?;
        let flag = arg_bool(state, 2);
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.clips_children = flag;
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "does_clip_children", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let v = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .is_some_and(|n| n.clips_children);
        push_vals(state, &[Val::Bool(v)])
    })?;

    lua.table_set_function(&host, "set_clamped_to_screen", |state| {
        let id = arg_u64(state, 1)?;
        let flag = arg_bool(state, 2);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.clamped_to_screen = flag;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "is_clamped_to_screen", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let v = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .is_some_and(|n| n.clamped_to_screen);
        push_vals(state, &[Val::Bool(v)])
    })?;

    lua.table_set_function(&host, "set_movable", |state| {
        let id = arg_u64(state, 1)?;
        let flag = arg_bool(state, 2);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.movable = flag;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "is_movable", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let v = core.lock().expect("lock").nodes.get(&id).is_some_and(|n| n.movable);
        push_vals(state, &[Val::Bool(v)])
    })?;

    lua.table_set_function(&host, "enable_mouse", |state| {
        let id = arg_u64(state, 1)?;
        let flag = arg_bool(state, 2);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.mouse_enabled = flag;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "is_mouse_enabled", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let v = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .is_some_and(|n| n.mouse_enabled);
        push_vals(state, &[Val::Bool(v)])
    })?;

    lua.table_set_function(&host, "enable_mouse_wheel", |state| {
        let id = arg_u64(state, 1)?;
        let flag = arg_bool(state, 2);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.mouse_wheel_enabled = flag;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "is_mouse_wheel_enabled", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let v = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .is_some_and(|n| n.mouse_wheel_enabled);
        push_vals(state, &[Val::Bool(v)])
    })?;

    lua.table_set_function(&host, "enable_keyboard", |state| {
        let id = arg_u64(state, 1)?;
        let flag = arg_bool(state, 2);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.keyboard_enabled = flag;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_hit_rect_insets", |state| {
        let id = arg_u64(state, 1)?;
        let insets = [
            arg_f32(state, 2, 0.0),
            arg_f32(state, 3, 0.0),
            arg_f32(state, 4, 0.0),
            arg_f32(state, 5, 0.0),
        ];
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.hit_rect_insets = insets;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_enabled", |state| {
        let id = arg_u64(state, 1)?;
        let flag = arg_bool(state, 2);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.enabled = flag;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "is_enabled", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let v = core.lock().expect("lock").nodes.get(&id).is_some_and(|n| n.enabled);
        push_vals(state, &[Val::Bool(v)])
    })?;

    lua.table_set_function(&host, "register_event", |state| {
        let id = arg_u64(state, 1)?;
        let ev = arg_opt_str(state, 2).unwrap_or_default();
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            if !n.registered_events.contains(&ev) {
                n.registered_events.push(ev);
            }
            return push_vals(state, &[Val::Bool(true)]);
        }
        push_vals(state, &[Val::Bool(false)])
    })?;

    lua.table_set_function(&host, "unregister_event", |state| {
        let id = arg_u64(state, 1)?;
        let ev = arg_opt_str(state, 2).unwrap_or_default();
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.registered_events.retain(|e| e != &ev);
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "register_all_events", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.registered_all_events = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "unregister_all_events", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.registered_events.clear();
            n.registered_all_events = false;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "is_event_registered", |state| {
        let id = arg_u64(state, 1)?;
        let ev = arg_opt_str(state, 2).unwrap_or_default();
        let core = core_arc(state)?;
        let reg = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .is_some_and(|n| n.registered_all_events || n.registered_events.contains(&ev));
        push_vals(state, &[Val::Bool(reg)])
    })?;

    lua.table_set_function(&host, "get_children", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let ids = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .map(|n| n.children.clone())
            .unwrap_or_default();
        let t = state.gc.alloc_table(lychee_lua_vm::vm::table::Table::new());
        for (i, cid) in ids.iter().enumerate() {
            if let Some(tbl) = state.gc.tables.get_mut(t) {
                tbl.raw_set(
                    Val::Num((i + 1) as f64),
                    Val::Num(*cid as f64),
                    &state.gc.string_arena,
                )?;
            }
        }
        push_vals(state, &[Val::Table(t)])
    })?;

    lua.table_set_function(&host, "get_regions", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let ids = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .map(|n| n.regions.clone())
            .unwrap_or_default();
        let t = state.gc.alloc_table(lychee_lua_vm::vm::table::Table::new());
        for (i, cid) in ids.iter().enumerate() {
            if let Some(tbl) = state.gc.tables.get_mut(t) {
                tbl.raw_set(
                    Val::Num((i + 1) as f64),
                    Val::Num(*cid as f64),
                    &state.gc.string_arena,
                )?;
            }
        }
        push_vals(state, &[Val::Table(t)])
    })?;

    lua.table_set_function(&host, "visible_frame_ids", |state| {
        let core = core_arc(state)?;
        let ids: Vec<u64> = {
            let g = core.lock().expect("lock");
            g.nodes
                .keys()
                .copied()
                .filter(|&id| is_node_visible(&g.nodes, id))
                .collect()
        };
        let t = state.gc.alloc_table(lychee_lua_vm::vm::table::Table::new());
        for (i, fid) in ids.iter().enumerate() {
            if let Some(tbl) = state.gc.tables.get_mut(t) {
                tbl.raw_set(
                    Val::Num((i + 1) as f64),
                    Val::Num(*fid as f64),
                    &state.gc.string_arena,
                )?;
            }
        }
        push_vals(state, &[Val::Table(t)])
    })?;

    // Texture setters/getters
    lua.table_set_function(&host, "set_texture", |state| {
        let id = arg_u64(state, 1)?;
        let path = arg_opt_str(state, 2);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.texture_path = path;
            n.color_texture = None;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_texture", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let p = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .and_then(|n| n.texture_path.clone());
        let v = match p {
            Some(s) => intern_str(state, &s),
            None => Val::Nil,
        };
        push_vals(state, &[v])
    })?;

    lua.table_set_function(&host, "set_color_texture", |state| {
        let id = arg_u64(state, 1)?;
        let c = [
            arg_f32(state, 2, 0.0),
            arg_f32(state, 3, 0.0),
            arg_f32(state, 4, 0.0),
            arg_f32(state, 5, 1.0),
        ];
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.color_texture = Some(c);
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_vertex_color", |state| {
        let id = arg_u64(state, 1)?;
        let c = [
            arg_f32(state, 2, 1.0),
            arg_f32(state, 3, 1.0),
            arg_f32(state, 4, 1.0),
            arg_f32(state, 5, 1.0),
        ];
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.vertex_color = c;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_vertex_color", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let c = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .map(|n| n.vertex_color)
            .unwrap_or([1.0; 4]);
        push_vals(
            state,
            &[
                Val::Num(c[0] as f64),
                Val::Num(c[1] as f64),
                Val::Num(c[2] as f64),
                Val::Num(c[3] as f64),
            ],
        )
    })?;

    lua.table_set_function(&host, "set_tex_coord", |state| {
        let id = arg_u64(state, 1)?;
        let tc = [
            arg_f32(state, 2, 0.0),
            arg_f32(state, 3, 1.0),
            arg_f32(state, 4, 0.0),
            arg_f32(state, 5, 1.0),
        ];
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.tex_coords = tc;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_tex_coord", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let tc = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .map(|n| n.tex_coords)
            .unwrap_or([0.0, 1.0, 0.0, 1.0]);
        push_vals(
            state,
            &[
                Val::Num(tc[0] as f64),
                Val::Num(tc[1] as f64),
                Val::Num(tc[2] as f64),
                Val::Num(tc[3] as f64),
            ],
        )
    })?;

    lua.table_set_function(&host, "set_atlas", |state| {
        let id = arg_u64(state, 1)?;
        let name = arg_opt_str(state, 2).unwrap_or_default();
        let use_size = arg_bool(state, 3);
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        let lookup = g.data_provider.atlas_by_name(&name);
        if let Some(n) = g.nodes.get_mut(&id) {
            n.atlas_name = Some(name);
            if let DataLookup::Found { value, .. } = lookup {
                n.texture_path = Some(value.file);
                n.tex_coords = [
                    value.left_tex_coord,
                    value.right_tex_coord,
                    value.top_tex_coord,
                    value.bottom_tex_coord,
                ];
                if use_size {
                    n.explicit_width = Some(value.width as f32);
                    n.explicit_height = Some(value.height as f32);
                }
            }
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_atlas", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let a = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .and_then(|n| n.atlas_name.clone());
        let v = match a {
            Some(s) => intern_str(state, &s),
            None => Val::Nil,
        };
        push_vals(state, &[v])
    })?;

    lua.table_set_function(&host, "set_blend_mode", |state| {
        let id = arg_u64(state, 1)?;
        let mode = UiBlendMode::from_wow_token(&arg_opt_str(state, 2).unwrap_or_default());
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.blend_mode = mode;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_blend_mode", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let m = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .map(|n| match n.blend_mode {
                UiBlendMode::Disable => "DISABLE",
                UiBlendMode::Blend => "BLEND",
                UiBlendMode::AlphaKey => "ALPHAKEY",
                UiBlendMode::Add => "ADD",
                UiBlendMode::Mod => "MOD",
                UiBlendMode::Mod2x => "MOD2X",
            })
            .unwrap_or("BLEND");
        let v = intern_str(state, m);
        push_vals(state, &[v])
    })?;

    lua.table_set_function(&host, "set_anim_transform", |state| {
        let id = arg_u64(state, 1)?;
        let alpha = arg_f32(state, 2, 1.0).clamp(0.0, 1.0);
        let ox = arg_f32(state, 3, 0.0);
        let oy = arg_f32(state, 4, 0.0);
        let sx = arg_f32(state, 5, 1.0).max(0.0);
        let sy = arg_f32(state, 6, 1.0).max(0.0);
        let rot = arg_f32(state, 7, 0.0);
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.anim_alpha = alpha;
            n.anim_offset = [ox, oy];
            n.anim_scale = [sx, sy];
            n.anim_rotation = rot;
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_rotation", |state| {
        let id = arg_u64(state, 1)?;
        let r = arg_f32(state, 2, 0.0);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.rotation = r;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_tile", |state| {
        let id = arg_u64(state, 1)?;
        let h = match arg_val(state, 2) {
            Val::Bool(b) => Some(b),
            _ => None,
        };
        let v = match arg_val(state, 3) {
            Val::Bool(b) => Some(b),
            _ => None,
        };
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            let cur_h = matches!(n.address_mode, TexAddressMode::TileU | TexAddressMode::TileUv);
            let cur_v = matches!(n.address_mode, TexAddressMode::TileV | TexAddressMode::TileUv);
            let nh = h.unwrap_or(cur_h);
            let nv = v.unwrap_or(cur_v);
            n.address_mode = match (nh, nv) {
                (false, false) => TexAddressMode::Clamp,
                (true, false) => TexAddressMode::TileU,
                (false, true) => TexAddressMode::TileV,
                (true, true) => TexAddressMode::TileUv,
            };
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_desaturated", |state| {
        let id = arg_u64(state, 1)?;
        let d = arg_bool(state, 2);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.desaturated = d;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "add_mask_texture", |state| {
        let id = arg_u64(state, 1)?;
        let mask_id = arg_u64(state, 2)?;
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id)
            && !n.mask_textures.contains(&mask_id)
        {
            n.mask_textures.push(mask_id);
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "remove_mask_texture", |state| {
        let id = arg_u64(state, 1)?;
        let mask_id = arg_u64(state, 2)?;
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.mask_textures.retain(|&m| m != mask_id);
        }
        Ok(0)
    })?;

    // Text / FontString / EditBox
    lua.table_set_function(&host, "set_font", |state| {
        let id = arg_u64(state, 1)?;
        let font = arg_opt_str(state, 2).unwrap_or_else(|| "Fonts\\FRIZQT__.TTF".to_owned());
        let height = arg_f32(state, 3, 14.0).max(1.0);
        let flags = arg_opt_str(state, 4).unwrap_or_default().to_ascii_uppercase();
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.font_key = font;
            n.font_height = height;
            n.font_outline = if flags.contains("THICKOUTLINE") {
                FontOutlineMode::ThickOutline
            } else if flags.contains("OUTLINE") {
                FontOutlineMode::Outline
            } else {
                FontOutlineMode::None
            };
            n.font_monochrome = flags.contains("MONOCHROME");
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_font", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let (f, h, flags) = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .map(|n| {
                let mut fl = match n.font_outline {
                    FontOutlineMode::None => String::new(),
                    FontOutlineMode::Outline => "OUTLINE".to_owned(),
                    FontOutlineMode::ThickOutline => "THICKOUTLINE".to_owned(),
                };
                if n.font_monochrome {
                    if !fl.is_empty() {
                        fl.push(',');
                    }
                    fl.push_str("MONOCHROME");
                }
                (n.font_key.clone(), n.font_height, fl)
            })
            .unwrap_or_else(|| ("Fonts\\FRIZQT__.TTF".to_owned(), 14.0, String::new()));
        let vf = intern_str(state, &f);
        let vfl = intern_str(state, &flags);
        push_vals(state, &[vf, Val::Num(h as f64), vfl])
    })?;

    lua.table_set_function(&host, "set_text", |state| {
        let id = arg_u64(state, 1)?;
        let text = arg_opt_str(state, 2).unwrap_or_default();
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.cursor_position = text.chars().count();
            n.text = text;
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_text", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let t = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .map(|n| n.text.clone())
            .unwrap_or_default();
        let v = intern_str(state, &t);
        push_vals(state, &[v])
    })?;

    lua.table_set_function(&host, "editbox_insert", |state| {
        let id = arg_u64(state, 1)?;
        let ins = arg_opt_str(state, 2).unwrap_or_default();
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            let b = char_to_byte_index(&n.text, n.cursor_position);
            n.text.insert_str(b, &ins);
            n.cursor_position += ins.chars().count();
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_text_color", |state| {
        let id = arg_u64(state, 1)?;
        let c = [
            arg_f32(state, 2, 1.0),
            arg_f32(state, 3, 1.0),
            arg_f32(state, 4, 1.0),
            arg_f32(state, 5, 1.0),
        ];
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.text_color = c;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_text_color", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let c = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .map(|n| n.text_color)
            .unwrap_or([1.0; 4]);
        push_vals(
            state,
            &[
                Val::Num(c[0] as f64),
                Val::Num(c[1] as f64),
                Val::Num(c[2] as f64),
                Val::Num(c[3] as f64),
            ],
        )
    })?;

    lua.table_set_function(&host, "set_shadow_offset", |state| {
        let id = arg_u64(state, 1)?;
        let x = arg_f32(state, 2, 0.0);
        let y = arg_f32(state, 3, 0.0);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.shadow_offset = [x, y];
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_shadow_color", |state| {
        let id = arg_u64(state, 1)?;
        let c = [
            arg_f32(state, 2, 0.0),
            arg_f32(state, 3, 0.0),
            arg_f32(state, 4, 0.0),
            arg_f32(state, 5, 1.0),
        ];
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.shadow_color = c;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_justify", |state| {
        let id = arg_u64(state, 1)?;
        let jh = arg_opt_str(state, 2);
        let jv = arg_opt_str(state, 3);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            if let Some(h) = jh {
                n.justify_h = h;
            }
            if let Some(v) = jv {
                n.justify_v = v;
            }
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_word_wrap", |state| {
        let id = arg_u64(state, 1)?;
        let flag = arg_bool(state, 2);
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.word_wrap = flag;
            g.layout_dirty = true;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "measure_text", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let g = core.lock().expect("lock");
        let metrics = g.nodes.get(&id).map(|n| {
            g.text_measurer.measure(&TextMeasureRequest {
                text: &n.text,
                font_key: &n.font_key,
                font_height: n.font_height,
                max_width: n.explicit_width,
                word_wrap: n.word_wrap,
            })
        });
        let (w, h, lines) = metrics
            .map(|m| (m.width, m.height, m.line_count))
            .unwrap_or((0.0, 0.0, 1));
        push_vals(
            state,
            &[Val::Num(w as f64), Val::Num(h as f64), Val::Num(lines as f64)],
        )
    })?;

    lua.table_set_function(&host, "set_auto_focus", |state| {
        let id = arg_u64(state, 1)?;
        let f = arg_bool(state, 2);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.auto_focus = f;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "is_auto_focus", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let v = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .is_some_and(|n| n.auto_focus);
        push_vals(state, &[Val::Bool(v)])
    })?;

    lua.table_set_function(&host, "set_multi_line", |state| {
        let id = arg_u64(state, 1)?;
        let f = arg_bool(state, 2);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.multi_line = f;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "is_multi_line", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let v = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .is_some_and(|n| n.multi_line);
        push_vals(state, &[Val::Bool(v)])
    })?;

    lua.table_set_function(&host, "set_text_insets", |state| {
        let id = arg_u64(state, 1)?;
        let insets = [
            arg_f32(state, 2, 0.0),
            arg_f32(state, 3, 0.0),
            arg_f32(state, 4, 0.0),
            arg_f32(state, 5, 0.0),
        ];
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.text_insets = insets;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_focused_editbox", |state| {
        let core = core_arc(state)?;
        let v = core
            .lock()
            .expect("lock")
            .focused_editbox
            .map(|id| Val::Num(id as f64))
            .unwrap_or(Val::Nil);
        push_vals(state, &[v])
    })?;

    lua.table_set_function(&host, "set_focused_editbox", |state| {
        let fid = arg_opt_u64(state, 1);
        let core = core_arc(state)?;
        core.lock().expect("lock").focused_editbox = fid;
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_hovered_frame", |state| {
        let core = core_arc(state)?;
        let v = core
            .lock()
            .expect("lock")
            .hovered_frame
            .map(|id| Val::Num(id as f64))
            .unwrap_or(Val::Nil);
        push_vals(state, &[v])
    })?;

    lua.table_set_function(&host, "set_cursor_position", |state| {
        let id = arg_u64(state, 1)?;
        let pos = arg_f32(state, 2, 0.0).max(0.0) as usize;
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            let max_pos = n.text.chars().count();
            n.cursor_position = pos.min(max_pos);
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_cursor_position", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let pos = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .map(|n| n.cursor_position)
            .unwrap_or(0);
        push_vals(state, &[Val::Num(pos as f64)])
    })?;

    // Slider / StatusBar
    lua.table_set_function(&host, "set_orientation", |state| {
        let id = arg_u64(state, 1)?;
        let ori = arg_opt_str(state, 2).unwrap_or_else(|| "VERTICAL".to_owned());
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.orientation = ori;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_orientation", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let o = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .map(|n| n.orientation.clone())
            .unwrap_or_else(|| "VERTICAL".to_owned());
        let v = intern_str(state, &o);
        push_vals(state, &[v])
    })?;

    lua.table_set_function(&host, "set_min_max_values", |state| {
        let id = arg_u64(state, 1)?;
        let lo = arg_f32(state, 2, 0.0);
        let hi = arg_f32(state, 3, 0.0).max(lo);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.min_value = lo;
            n.max_value = hi;
            n.value = n.value.clamp(lo, hi);
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_min_max_values", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let (lo, hi) = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .map(|n| (n.min_value, n.max_value))
            .unwrap_or((0.0, 0.0));
        push_vals(state, &[Val::Num(lo as f64), Val::Num(hi as f64)])
    })?;

    lua.table_set_function(&host, "set_value", |state| {
        let id = arg_u64(state, 1)?;
        let val = arg_f32(state, 2, 0.0);
        let core = core_arc(state)?;
        let clamped = if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.value = val.clamp(n.min_value, n.max_value);
            n.value
        } else {
            val
        };
        push_vals(state, &[Val::Num(clamped as f64)])
    })?;

    lua.table_set_function(&host, "get_value", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let v = core.lock().expect("lock").nodes.get(&id).map(|n| n.value).unwrap_or(0.0);
        push_vals(state, &[Val::Num(v as f64)])
    })?;

    lua.table_set_function(&host, "set_value_step", |state| {
        let id = arg_u64(state, 1)?;
        let step = arg_f32(state, 2, 0.0).max(0.0);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.value_step = step;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_obey_step_on_drag", |state| {
        let id = arg_u64(state, 1)?;
        let flag = arg_bool(state, 2);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.obey_step_on_drag = flag;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_thumb_texture", |state| {
        let id = arg_u64(state, 1)?;
        let tid = arg_opt_u64(state, 2);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.thumb_texture = tid;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_thumb_texture", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let v = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .and_then(|n| n.thumb_texture)
            .map(|tid| Val::Num(tid as f64))
            .unwrap_or(Val::Nil);
        push_vals(state, &[v])
    })?;

    // ScrollFrame
    lua.table_set_function(&host, "set_scroll_child", |state| {
        let id = arg_u64(state, 1)?;
        let cid = arg_u64(state, 2)?;
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.scroll_child = Some(cid);
        }
        if let Some(child) = g.nodes.get_mut(&cid) {
            child.parent = Some(id);
        }
        g.layout_dirty = true;
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_scroll_child", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let v = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .and_then(|n| n.scroll_child)
            .map(|cid| Val::Num(cid as f64))
            .unwrap_or(Val::Nil);
        push_vals(state, &[v])
    })?;

    lua.table_set_function(&host, "set_vertical_scroll", |state| {
        let id = arg_u64(state, 1)?;
        let off = arg_f32(state, 2, 0.0).max(0.0);
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.vertical_scroll = off;
            g.layout_dirty = true;
        }
        push_vals(state, &[Val::Num(off as f64)])
    })?;

    lua.table_set_function(&host, "get_vertical_scroll", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let v = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .map(|n| n.vertical_scroll)
            .unwrap_or(0.0);
        push_vals(state, &[Val::Num(v as f64)])
    })?;

    lua.table_set_function(&host, "set_horizontal_scroll", |state| {
        let id = arg_u64(state, 1)?;
        let off = arg_f32(state, 2, 0.0).max(0.0);
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        if let Some(n) = g.nodes.get_mut(&id) {
            n.horizontal_scroll = off;
            g.layout_dirty = true;
        }
        push_vals(state, &[Val::Num(off as f64)])
    })?;

    lua.table_set_function(&host, "get_horizontal_scroll", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let v = core
            .lock()
            .expect("lock")
            .nodes
            .get(&id)
            .map(|n| n.horizontal_scroll)
            .unwrap_or(0.0);
        push_vals(state, &[Val::Num(v as f64)])
    })?;

    lua.table_set_function(&host, "get_vertical_scroll_range", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        g.ensure_layout();
        let view_h = g.computed.get(&id).map(|c| c.wow_rect.height).unwrap_or(0.0);
        let child_h = g
            .nodes
            .get(&id)
            .and_then(|n| n.scroll_child)
            .and_then(|cid| g.computed.get(&cid))
            .map(|c| c.wow_rect.height)
            .unwrap_or(0.0);
        push_vals(state, &[Val::Num((child_h - view_h).max(0.0) as f64)])
    })?;

    lua.table_set_function(&host, "get_horizontal_scroll_range", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        g.ensure_layout();
        let view_w = g.computed.get(&id).map(|c| c.wow_rect.width).unwrap_or(0.0);
        let child_w = g
            .nodes
            .get(&id)
            .and_then(|n| n.scroll_child)
            .and_then(|cid| g.computed.get(&cid))
            .map(|c| c.wow_rect.width)
            .unwrap_or(0.0);
        push_vals(state, &[Val::Num((child_w - view_w).max(0.0) as f64)])
    })?;

    // Backdrop & Cooldown
    lua.table_set_function(&host, "set_backdrop_edge_size", |state| {
        let id = arg_u64(state, 1)?;
        let sz = arg_f32(state, 2, 1.0);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.backdrop_edge_size = sz;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_backdrop_color", |state| {
        let id = arg_u64(state, 1)?;
        let c = [
            arg_f32(state, 2, 0.0),
            arg_f32(state, 3, 0.0),
            arg_f32(state, 4, 0.0),
            arg_f32(state, 5, 1.0),
        ];
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.backdrop_bg = Some(c);
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_backdrop_border_color", |state| {
        let id = arg_u64(state, 1)?;
        let c = [
            arg_f32(state, 2, 0.0),
            arg_f32(state, 3, 0.0),
            arg_f32(state, 4, 0.0),
            arg_f32(state, 5, 1.0),
        ];
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.backdrop_border = Some(c);
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "clear_backdrop", |state| {
        let id = arg_u64(state, 1)?;
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.backdrop_bg = None;
            n.backdrop_border = None;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_cooldown", |state| {
        let id = arg_u64(state, 1)?;
        let start = arg_f32(state, 2, 0.0) as f64;
        let dur = arg_f32(state, 3, 0.0) as f64;
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.cooldown_start = start;
            n.cooldown_duration = dur;
        }
        Ok(0)
    })?;

    lua.table_set_function(&host, "set_cooldown_reverse", |state| {
        let id = arg_u64(state, 1)?;
        let flag = arg_bool(state, 2);
        let core = core_arc(state)?;
        if let Some(n) = core.lock().expect("lock").nodes.get_mut(&id) {
            n.cooldown_reverse = flag;
        }
        Ok(0)
    })?;

    // World / Profile / Clock / Timers / Logging / DataProvider queries
    lua.table_set_function(&host, "get_build_info", |state| {
        let core = core_arc(state)?;
        let (ver, build_str, iface) = {
            let g = core.lock().expect("lock");
            (
                g.config.profile.build_version.clone(),
                g.config.profile.build_number.to_string(),
                g.config.profile.interface_version as f64,
            )
        };
        let v1 = intern_str(state, &ver);
        let v2 = intern_str(state, &build_str);
        let v3 = intern_str(state, "Dec 09 2026");
        push_vals(state, &[v1, v2, v3, Val::Num(iface)])
    })?;

    lua.table_set_function(&host, "get_locale", |state| {
        let core = core_arc(state)?;
        let loc = core.lock().expect("lock").config.profile.locale.clone();
        let v = intern_str(state, &loc);
        push_vals(state, &[v])
    })?;

    lua.table_set_function(&host, "get_time", |state| {
        let core = core_arc(state)?;
        let t = core.lock().expect("lock").clock.seconds();
        push_vals(state, &[Val::Num(t)])
    })?;

    lua.table_set_function(&host, "in_combat", |state| {
        let core = core_arc(state)?;
        let c = core.lock().expect("lock").world.in_combat;
        push_vals(state, &[Val::Bool(c)])
    })?;

    lua.table_set_function(&host, "is_logged_in", |state| {
        let core = core_arc(state)?;
        let v = core.lock().expect("lock").logged_in;
        push_vals(state, &[Val::Bool(v)])
    })?;

    lua.table_set_function(&host, "unit_exists", |state| {
        let unit = arg_opt_str(state, 1).unwrap_or_default();
        let core = core_arc(state)?;
        let ok = core.lock().expect("lock").world.units.contains_key(&unit);
        push_vals(state, &[Val::Bool(ok)])
    })?;

    lua.table_set_function(&host, "unit_full_name", |state| {
        let unit = arg_opt_str(state, 1).unwrap_or_default();
        let core = core_arc(state)?;
        let name = core
            .lock()
            .expect("lock")
            .world
            .units
            .get(&unit)
            .map(|u| u.name.clone());
        match name {
            Some(n) => {
                let vn = intern_str(state, &n);
                let vr = intern_str(state, "Illidan");
                push_vals(state, &[vn, vr])
            }
            None => push_vals(state, &[Val::Nil, Val::Nil]),
        }
    })?;

    lua.table_set_function(&host, "unit_guid", |state| {
        let unit = arg_opt_str(state, 1).unwrap_or_default();
        let core = core_arc(state)?;
        let guid = core
            .lock()
            .expect("lock")
            .world
            .units
            .get(&unit)
            .map(|u| u.guid.clone());
        let v = match guid {
            Some(s) => intern_str(state, &s),
            None => Val::Nil,
        };
        push_vals(state, &[v])
    })?;

    lua.table_set_function(&host, "unit_class", |state| {
        let unit = arg_opt_str(state, 1).unwrap_or_default();
        let core = core_arc(state)?;
        let cls = core
            .lock()
            .expect("lock")
            .world
            .units
            .get(&unit)
            .map(|u| u.class_file.clone());
        match cls {
            Some(c) => {
                let v1 = intern_str(state, &c);
                let v2 = intern_str(state, &c);
                push_vals(state, &[v1, v2, Val::Num(8.0)])
            }
            None => push_vals(state, &[Val::Nil, Val::Nil, Val::Nil]),
        }
    })?;

    lua.table_set_function(&host, "unit_level", |state| {
        let unit = arg_opt_str(state, 1).unwrap_or_default();
        let core = core_arc(state)?;
        let lvl = core
            .lock()
            .expect("lock")
            .world
            .units
            .get(&unit)
            .map(|u| u.level)
            .unwrap_or(0);
        push_vals(state, &[Val::Num(lvl as f64)])
    })?;

    lua.table_set_function(&host, "unit_health", |state| {
        let unit = arg_opt_str(state, 1).unwrap_or_default();
        let core = core_arc(state)?;
        let hp = core
            .lock()
            .expect("lock")
            .world
            .units
            .get(&unit)
            .map(|u| u.health)
            .unwrap_or(0);
        push_vals(state, &[Val::Num(hp as f64)])
    })?;

    lua.table_set_function(&host, "unit_health_max", |state| {
        let unit = arg_opt_str(state, 1).unwrap_or_default();
        let core = core_arc(state)?;
        let hp = core
            .lock()
            .expect("lock")
            .world
            .units
            .get(&unit)
            .map(|u| u.max_health)
            .unwrap_or(0);
        push_vals(state, &[Val::Num(hp as f64)])
    })?;

    lua.table_set_function(&host, "unit_power", |state| {
        let unit = arg_opt_str(state, 1).unwrap_or_default();
        let core = core_arc(state)?;
        let p = core
            .lock()
            .expect("lock")
            .world
            .units
            .get(&unit)
            .map(|u| u.power)
            .unwrap_or(0);
        push_vals(state, &[Val::Num(p as f64)])
    })?;

    lua.table_set_function(&host, "unit_power_max", |state| {
        let unit = arg_opt_str(state, 1).unwrap_or_default();
        let core = core_arc(state)?;
        let p = core
            .lock()
            .expect("lock")
            .world
            .units
            .get(&unit)
            .map(|u| u.max_power)
            .unwrap_or(0);
        push_vals(state, &[Val::Num(p as f64)])
    })?;

    lua.table_set_function(&host, "modifier_down", |state| {
        let which = arg_opt_str(state, 1).unwrap_or_default();
        let core = core_arc(state)?;
        let m = core.lock().expect("lock").modifiers;
        let v = match which.as_str() {
            "shift" => m[0],
            "ctrl" => m[1],
            "alt" => m[2],
            _ => false,
        };
        push_vals(state, &[Val::Bool(v)])
    })?;

    lua.table_set_function(&host, "get_screen_size", |state| {
        let core = core_arc(state)?;
        let g = core.lock().expect("lock");
        let ppu = wow_pixels_per_unit(g.config.viewport_height, g.config.ui_scale) as f64;
        let w = g.config.viewport_width as f64 / ppu;
        let h = g.config.viewport_height as f64 / ppu;
        push_vals(state, &[Val::Num(w), Val::Num(h)])
    })?;

    lua.table_set_function(&host, "get_physical_screen_size", |state| {
        let core = core_arc(state)?;
        let g = core.lock().expect("lock");
        push_vals(
            state,
            &[
                Val::Num(g.config.viewport_width as f64),
                Val::Num(g.config.viewport_height as f64),
            ],
        )
    })?;

    lua.table_set_function(&host, "get_cvar", |state| {
        let name = arg_opt_str(state, 1).unwrap_or_default();
        let core = core_arc(state)?;
        let val = {
            let g = core.lock().expect("lock");
            if let Some(v) = g.world.cvars.get(&name) {
                Some(v.clone())
            } else if let DataLookup::Found { value, .. } = g.data_provider.cvar_meta(&name) {
                Some(value.default_value)
            } else {
                None
            }
        };
        let v = match val {
            Some(s) => intern_str(state, &s),
            None => Val::Nil,
        };
        push_vals(state, &[v])
    })?;

    lua.table_set_function(&host, "set_cvar", |state| {
        let name = arg_opt_str(state, 1).unwrap_or_default();
        let val = arg_opt_str(state, 2).unwrap_or_default();
        let core = core_arc(state)?;
        core.lock().expect("lock").world.cvars.insert(name, val);
        Ok(0)
    })?;

    lua.table_set_function(&host, "schedule_timer", |state| {
        let timer_id = arg_u64(state, 1)?;
        let delay_us = arg_u64(state, 2)?;
        let core = core_arc(state)?;
        let mut g = core.lock().expect("lock");
        let due_us = g.clock.now_us.saturating_add(delay_us);
        let seq = g.next_timer_seq;
        g.next_timer_seq += 1;
        g.timers.push(ScheduledTimer {
            due_us,
            seq,
            timer_id,
        });
        Ok(0)
    })?;

    lua.table_set_function(&host, "record_print", |state| {
        let msg = arg_opt_str(state, 1).unwrap_or_default();
        let core = core_arc(state)?;
        core.lock().expect("lock").prints.push(msg);
        Ok(0)
    })?;

    lua.table_set_function(&host, "record_lua_error", |state| {
        let msg = arg_opt_str(state, 1).unwrap_or_default();
        let core = core_arc(state)?;
        core.lock().expect("lock").lua_errors.push(msg);
        Ok(0)
    })?;

    lua.table_set_function(&host, "get_addon_metadata", |state| {
        let addon = arg_opt_str(state, 1).unwrap_or_default();
        let field = arg_opt_str(state, 2).unwrap_or_default();
        let core = core_arc(state)?;
        let val = core
            .lock()
            .expect("lock")
            .addon_metadata
            .get(&addon)
            .and_then(|m| m.get(&field))
            .cloned();
        let v = match val {
            Some(s) => intern_str(state, &s),
            None => Val::Nil,
        };
        push_vals(state, &[v])
    })?;

    lua.table_set_function(&host, "is_addon_loaded", |state| {
        let addon = arg_opt_str(state, 1).unwrap_or_default();
        let core = core_arc(state)?;
        let ok = core.lock().expect("lock").loaded_addons.contains(&addon);
        push_vals(state, &[Val::Bool(ok)])
    })?;

    lua.table_set_function(&host, "get_atlas_info", |state| {
        let name = arg_opt_str(state, 1).unwrap_or_default();
        let core = core_arc(state)?;
        let lookup = {
            let mut g = core.lock().expect("lock");
            g.coverage.emulated_apis_called += 1;
            let res = g.data_provider.atlas_by_name(&name);
            if let DataLookup::EncryptedRow { table, row_id, .. } = &res {
                g.coverage
                    .encrypted_gaps
                    .push(format!("{table}:{row_id}"));
            }
            res
        };
        match lookup {
            DataLookup::Found { value, .. } => {
                let t = state.gc.alloc_table(lychee_lua_vm::vm::table::Table::new());
                let entries: [(&str, Val); 9] = [
                    ("file", intern_str(state, &value.file)),
                    ("fileDataID", Val::Num(value.file_data_id as f64)),
                    ("width", Val::Num(value.width as f64)),
                    ("height", Val::Num(value.height as f64)),
                    ("leftTexCoord", Val::Num(value.left_tex_coord as f64)),
                    ("rightTexCoord", Val::Num(value.right_tex_coord as f64)),
                    ("topTexCoord", Val::Num(value.top_tex_coord as f64)),
                    ("bottomTexCoord", Val::Num(value.bottom_tex_coord as f64)),
                    ("tilesHorizontally", Val::Bool(value.tiles_horizontally)),
                ];
                for (k, v) in entries {
                    let ks = intern_str(state, k);
                    if let Some(tbl) = state.gc.tables.get_mut(t) {
                        tbl.raw_set(ks, v, &state.gc.string_arena)?;
                    }
                }
                push_vals(state, &[Val::Table(t)])
            }
            _ => push_vals(state, &[Val::Nil]),
        }
    })?;

    lua.table_set_function(&host, "get_spell_name", |state| {
        let spell_id = arg_f32(state, 1, 0.0) as u32;
        let core = core_arc(state)?;
        let lookup = {
            let mut g = core.lock().expect("lock");
            g.coverage.emulated_apis_called += 1;
            g.data_provider.spell_name(spell_id)
        };
        match lookup {
            DataLookup::Found { value, .. } => {
                let v = intern_str(state, &value);
                push_vals(state, &[v])
            }
            _ => push_vals(state, &[Val::Nil]),
        }
    })?;

    lua.table_set_function(&host, "get_aura_by_index", |state| {
        let unit = arg_opt_str(state, 1).unwrap_or_default();
        let idx_1 = arg_f32(state, 2, 0.0) as usize;
        let core = core_arc(state)?;
        let aura = {
            let g = core.lock().expect("lock");
            if idx_1 == 0 {
                None
            } else {
                g.world
                    .auras
                    .get(&unit)
                    .and_then(|list| list.get(idx_1 - 1))
                    .cloned()
            }
        };
        push_aura_table(state, aura)
    })?;

    lua.table_set_function(&host, "get_aura_by_id", |state| {
        let unit = arg_opt_str(state, 1).unwrap_or_default();
        let aid = arg_f32(state, 2, 0.0) as u64;
        let core = core_arc(state)?;
        let aura = {
            let g = core.lock().expect("lock");
            g.world
                .auras
                .get(&unit)
                .and_then(|list| list.iter().find(|a| a.aura_instance_id == aid))
                .cloned()
        };
        push_aura_table(state, aura)
    })?;

    Ok(host)
}

fn push_aura_table(state: &mut LuaState, aura: Option<AuraRecord>) -> LuaResult<u32> {
    let Some(a) = aura else {
        return push_vals(state, &[Val::Nil]);
    };
    let t = state.gc.alloc_table(lychee_lua_vm::vm::table::Table::new());
    let name_val = intern_str(state, &a.name);
    let entries: [(&str, Val); 7] = [
        ("auraInstanceID", Val::Num(a.aura_instance_id as f64)),
        ("spellId", Val::Num(a.spell_id as f64)),
        ("name", name_val),
        ("applications", Val::Num(a.applications as f64)),
        ("duration", Val::Num(a.duration_sec)),
        ("expirationTime", Val::Num(a.expiration_time_sec)),
        ("isHelpful", Val::Bool(a.is_helpful)),
    ];
    for (k, v) in entries {
        let ks = intern_str(state, k);
        if let Some(tbl) = state.gc.tables.get_mut(t) {
            tbl.raw_set(ks, v, &state.gc.string_arena)?;
        }
    }
    push_vals(state, &[Val::Table(t)])
}
