// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-event/src/lib.rs, GPL-3.0-only).
//! Event system for WoW-style event dispatch.

use std::collections::{BTreeSet, HashMap};

mod known_events;
mod profile;
pub(crate) use profile::is_registerable_with_catalog;
pub use profile::{is_registerable_event, is_valid_event};
pub mod valid_events;
pub use valid_events::{
    callback_events, is_callback_event, is_restricted_event, restricted_events,
};

/// Common WoW events that addons typically use.
pub mod events {
    pub const PLAYER_LOGIN: &str = "PLAYER_LOGIN";
    pub const PLAYER_LOGOUT: &str = "PLAYER_LOGOUT";
    pub const PLAYER_ENTERING_WORLD: &str = "PLAYER_ENTERING_WORLD";
    pub const ADDON_LOADED: &str = "ADDON_LOADED";
    pub const VARIABLES_LOADED: &str = "VARIABLES_LOADED";
    pub const UPDATE_BINDINGS: &str = "UPDATE_BINDINGS";
    pub const DISPLAY_SIZE_CHANGED: &str = "DISPLAY_SIZE_CHANGED";
    pub const UI_SCALE_CHANGED: &str = "UI_SCALE_CHANGED";
    pub const PLAYER_TARGET_CHANGED: &str = "PLAYER_TARGET_CHANGED";
    pub const UNIT_HEALTH: &str = "UNIT_HEALTH";
    pub const UNIT_POWER_UPDATE: &str = "UNIT_POWER_UPDATE";
    pub const COMBAT_LOG_EVENT: &str = "COMBAT_LOG_EVENT";
    pub const CHAT_MSG_CHANNEL: &str = "CHAT_MSG_CHANNEL";
    pub const CHAT_MSG_SAY: &str = "CHAT_MSG_SAY";
    pub const CHAT_MSG_WHISPER: &str = "CHAT_MSG_WHISPER";
    pub const BAG_UPDATE: &str = "BAG_UPDATE";
    pub const BAG_UPDATE_DELAYED: &str = "BAG_UPDATE_DELAYED";
    pub const UPDATE_MOUSEOVER_UNIT: &str = "UPDATE_MOUSEOVER_UNIT";
}

/// Event queue for pending events.
#[derive(Debug, Default)]
pub struct EventQueue {
    pending: Vec<Event>,
}

/// An event with optional arguments.
#[derive(Debug, Clone)]
pub struct Event {
    pub name: String,
    pub args: Vec<EventArg>,
}

/// Event argument types.
#[derive(Debug, Clone)]
pub enum EventArg {
    String(String),
    Number(f64),
    Boolean(bool),
    Nil,
}

impl Event {
    /// Snapshot candidate IDs before invoking scripts, which may change registrations.
    pub fn listeners(&self, widgets: &crate::widget::WidgetRegistry) -> Vec<u64> {
        widgets.get_event_listeners(&self.name)
    }

    /// Resolve the current handler and unit filter immediately before a listener runs.
    pub fn handler_for(
        &self,
        id: u64,
        widgets: &crate::widget::WidgetRegistry,
        scripts: &ScriptRegistry,
    ) -> Option<i32> {
        let frame = widgets.get(id)?;
        if !frame.is_registered_for_event(&self.name) {
            return None;
        }
        if let Some(units) = frame.registered_unit_events.get(&self.name) {
            let Some(EventArg::String(unit)) = self.args.first() else {
                return None;
            };
            if !units.contains(unit) {
                return None;
            }
        }
        scripts.get(id, ScriptHandler::OnEvent)
    }
}

impl EventQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, event: Event) {
        self.pending.push(event);
    }

    pub fn push_simple(&mut self, name: &str) {
        self.pending.push(Event {
            name: name.to_string(),
            args: Vec::new(),
        });
    }

    pub fn drain(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.pending)
    }

    /// Read-only view into the pending queue — useful for tests that want to
    /// observe dispatched events without consuming them.
    pub fn pending(&self) -> &[Event] {
        &self.pending
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

macro_rules! script_handlers {
    ($($handler:ident),+ $(,)?) => {
        /// Script handlers that can be attached to widgets.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum ScriptHandler { $($handler),+ }

        impl ScriptHandler {
            pub fn from_str(name: &str) -> Option<Self> {
                match name {
                    $(stringify!($handler) => Some(Self::$handler),)+
                    // Forever Lua accepts this spelling in addition to the XML name.
                    "OnGamepadStick" => Some(Self::OnGamePadStick),
                    _ => None,
                }
            }

            pub fn as_str(&self) -> &'static str {
                match self { $(Self::$handler => stringify!($handler)),+ }
            }
        }
    };
}

script_handlers! {
    OnPause, OnTooltipAddMoney, OnTooltipSetQuest, PreClick, PostClick, OnEvent, OnUpdate,
    OnShow, OnHide, OnClick, OnEnter, OnLeave, OnMouseDown, OnMouseUp, OnDragStart, OnDragStop,
    OnReceiveDrag, OnMouseWheel, OnSizeChanged, OnLoad, OnAttributeChanged, OnTooltipCleared,
    OnTooltipSetItem, OnTooltipSetUnit, OnTooltipSetSpell, OnPostUpdate, OnPostShow, OnPostHide,
    OnPostClick, OnKeyDown, OnKeyUp, OnChar, OnEnterPressed, OnEscapePressed, OnTabPressed,
    OnSpacePressed, OnEditFocusGained, OnEditFocusLost, OnTextChanged, OnValueChanged,
    OnMinMaxChanged, OnVerticalScroll, OnHorizontalScroll, OnScrollRangeChanged, OnColorSelect,
    OnHyperlinkClick, OnHyperlinkEnter, OnHyperlinkLeave, OnDoubleClick, OnEnable, OnDisable,
    OnCursorChanged, OnInputLanguageChanged, OnAnimFinished, OnAnimStarted, OnFinished, OnLoop,
    OnPlay, OnStop, OnCooldownDone, OnGamePadButtonDown, OnGamePadButtonUp, OnGamePadStick,
    OnModelLoaded, OnModelCleared, OnDressModel, OnTooltipSetDefaultAnchor,
    OnTooltipSetFramestack, OnArrowPressed, OnButtonUpdate, OnError, OnExternalLink,
    OnMovieFinished, OnRequestNewSize, OnTextSet, OnUiMapChanged, OnSignal,
}

/// Storage for script handlers (references to Lua functions).
#[derive(Debug, Default)]
pub struct ScriptRegistry {
    /// Map of widget ID -> handler type -> Lua registry key
    handlers: HashMap<u64, HashMap<ScriptHandler, i32>>,
    /// Ordered set of widget IDs with an active `OnUpdate` handler.
    on_update_ids: BTreeSet<u64>,
    /// Monotonic counter bumped whenever `on_update_ids` changes.
    on_update_epoch: u64,
}

impl ScriptRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, widget_id: u64, handler: ScriptHandler, registry_key: i32) {
        self.handlers
            .entry(widget_id)
            .or_default()
            .insert(handler, registry_key);
        if handler == ScriptHandler::OnUpdate && self.on_update_ids.insert(widget_id) {
            self.on_update_epoch = self.on_update_epoch.wrapping_add(1);
        }
    }

    pub fn get(&self, widget_id: u64, handler: ScriptHandler) -> Option<i32> {
        self.handlers
            .get(&widget_id)
            .and_then(|h| h.get(&handler).copied())
    }

    pub fn remove(&mut self, widget_id: u64, handler: ScriptHandler) -> Option<i32> {
        if handler == ScriptHandler::OnUpdate && self.on_update_ids.remove(&widget_id) {
            self.on_update_epoch = self.on_update_epoch.wrapping_add(1);
        }
        self.handlers
            .get_mut(&widget_id)
            .and_then(|h| h.remove(&handler))
    }

    /// Remove all script handlers for a widget.
    pub fn remove_all(&mut self, widget_id: u64) {
        if self.on_update_ids.remove(&widget_id) {
            self.on_update_epoch = self.on_update_epoch.wrapping_add(1);
        }
        self.handlers.remove(&widget_id);
    }

    /// Widget IDs that currently have an `OnUpdate` script handler, in ascending ID order.
    pub fn on_update_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.on_update_ids.iter().copied()
    }

    pub fn on_update_epoch(&self) -> u64 {
        self.on_update_epoch
    }
}
