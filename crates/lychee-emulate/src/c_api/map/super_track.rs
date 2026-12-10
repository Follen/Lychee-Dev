// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_super_track.rs, GPL-3.0-only).
//! Supplied SuperTrack targets. Priority order is inferred pending R88dw evidence.

/// INFERRED, R88ff (native evidence pending): supplied engine navigation data.
#[derive(Debug, Clone, Copy)]
pub struct NavigationTarget {
    /// INFERRED, R88ff (native evidence pending): value reported by the target.
    pub state: i32,
    /// INFERRED, R88ff (native evidence pending): scenario distance in yards.
    pub distance: f64,
    /// VERIFIED (Retail 12.1.5.70688; R88ff): the query publishes this stored Boolean.
    pub clamped: bool,
    /// INFERRED, R88ff (native evidence pending): supplied screen coordinates.
    pub screen_x: f64,
    pub screen_y: f64,
}

#[derive(Debug, Clone, Default)]
pub struct SuperTrackState {
    /// INFERRED (simulator mapping): absent item text means no return values.
    pub item_name: Option<(String, String)>,
    /// Optional public projection of the saved quest ID; its tracking flag is separate.
    pub quest_id: Option<i32>,
    pub quest_tracking: bool,
    /// Selection presence is separate from saved type/ID values and the tracking flag.
    pub content: Option<(i32, i32)>,
    /// Saved values remain unchanged when the content selection clears.
    pub content_saved: (i32, i32),
    pub content_tracking: bool,
    /// Selection presence is separate from saved type/ID values and the tracking flag.
    pub map_pin: Option<(i32, i32)>,
    /// Saved values remain unchanged when the map-pin selection clears.
    pub map_pin_saved: (i32, i32),
    pub map_pin_tracking: bool,
    pub vignette: Option<String>,
    /// Retail vignette tracking is independent from the stored GUID.
    pub vignette_tracking: bool,
    /// User-waypoint tracking flag; the two native getterless flags stay unmodeled.
    pub user_waypoint: bool,
    /// INFERRED simulator default false; VERIFIED preserved when waypoint tracking starts.
    pub corpse: bool,
    /// Supplied navigation data is usable only while some target is super-tracked.
    pub navigation_target: Option<NavigationTarget>,
}

use crate::SourceFamily;
use crate::bridge::stack_val;
use crate::lua_api::{
    methods::{create_string, val_to_string},
    sim as borrow_state, sim_mut as borrow_state_mut,
};
use lychee_lua_vm::{LuaResult, RustFn, Val, vm::state::LuaState};
const METHODS: &[(&str, RustFn)] = &[
    ("GetSuperTrackedItemName", item_name),
    ("GetSuperTrackedQuestID", quest_id),
    ("GetSuperTrackedContent", content),
    ("GetSuperTrackedMapPin", map_pin),
    ("GetSuperTrackedVignette", vignette),
    (
        "IsSuperTrackingAnything",
        sim_get!(|host| host
            .super_track
            .highest_priority(host.profile.source_family)
            .is_some()),
    ),
    (
        "IsSuperTrackingQuest",
        sim_get!(|h| h.super_track.quest_tracking),
    ),
    (
        "IsSuperTrackingContent",
        sim_get!(|h| h.super_track.content_tracking),
    ),
    (
        "IsSuperTrackingMapPin",
        sim_get!(|h| h.super_track.map_pin_tracking),
    ),
    ("IsSuperTrackingCorpse", corpse),
    ("SetSuperTrackedQuestID", set_quest),
    ("SetSuperTrackedContent", set_content),
    ("ClearSuperTrackedContent", clear_content),
    ("ClearSuperTrackedMapPin", clear_map_pin),
    ("ClearAllSuperTracked", clear_all),
    ("SetSuperTrackedUserWaypoint", set_user_waypoint),
    ("IsSuperTrackingUserWaypoint", is_user_waypoint),
];

const MAP_PIN_USAGE: &str = "Usage: C_SuperTrack.SetSuperTrackedMapPin(type, typeID)";
const VIGNETTE_USAGE: &str = "Usage: C_SuperTrack.SetSuperTrackedVignette(vignetteGUID)";
const QUEST_USAGE: &str = "Usage: C_SuperTrack.SetSuperTrackedQuestID(questID)";
const SIGNED_ID_RANGE: &str = "outside of expected range -2147483648 to 2147483647";

const USER_WAYPOINT_SET_FUNCTION: &str = "C_SuperTrack.SetSuperTrackedUserWaypoint";
const USER_WAYPOINT_SET_USAGE: &str =
    "Usage: C_SuperTrack.SetSuperTrackedUserWaypoint(superTracked)";

pub(super) fn register(state: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(state, "C_SuperTrack", METHODS)?;
    if borrow_state(state)?
        .profile
        .source_family
        .is_mainline_family()
    {
        c_ns!(state, "C_SuperTrack", {
            "SetSuperTrackedMapPin" => set_map_pin,
            "SetSuperTrackedVignette" => set_vignette,
            "GetHighestPrioritySuperTrackingType" => sim_get!(|host| {
                host.super_track
                    .highest_priority(host.profile.source_family)
            }),
        })?;
    }
    Ok(())
}
fn supplied_id(state: &LuaState, index: i32) -> LuaResult<i32> {
    let n = stack_val(state, index)
        .as_number()
        .filter(|n| signed_range_contains(*n) && n.fract() == 0.0)
        .ok_or_else(|| {
            lychee_lua_vm::runtime_error("SuperTrack ID must be a finite i32 integer")
        })?;
    Ok(n as i32)
}
fn bad_argument(index: i32, function: &str, reason: &str) -> lychee_lua_vm::LuaError {
    lychee_lua_vm::runtime_error(format!("bad argument #{index} to '{function}' ({reason})"))
}
// Enum.SuperTrackingType values follow the zero-based order in addon_system.rs.
const SUPER_TRACKING_TYPE_QUEST: i32 = 0;
const SUPER_TRACKING_TYPE_USER_WAYPOINT: i32 = 1;
const SUPER_TRACKING_TYPE_CORPSE: i32 = 2;
const SUPER_TRACKING_TYPE_CONTENT: i32 = 4;
const SUPER_TRACKING_TYPE_MAP_PIN: i32 = 6;
const SUPER_TRACKING_TYPE_VIGNETTE: i32 = 7;

impl SuperTrackState {
    /// Return the first of the six modeled flags in inferred R88dw priority order.
    /// Two native getterless flags remain unmodeled (R88j.5–6).
    fn highest_priority(&self, family: SourceFamily) -> Option<i32> {
        let vignette = match family {
            SourceFamily::Mainline => self.vignette_tracking,
            _ => self.vignette.is_some(),
        };
        [
            (self.quest_tracking, SUPER_TRACKING_TYPE_QUEST),
            (self.content_tracking, SUPER_TRACKING_TYPE_CONTENT),
            (self.map_pin_tracking, SUPER_TRACKING_TYPE_MAP_PIN),
            (vignette, SUPER_TRACKING_TYPE_VIGNETTE),
            (self.user_waypoint, SUPER_TRACKING_TYPE_USER_WAYPOINT),
            (self.corpse, SUPER_TRACKING_TYPE_CORPSE),
        ]
        .into_iter()
        .find_map(|(active, kind)| active.then_some(kind))
    }

    /// Changing the primary selection preserves the saved pin/content IDs and corpse flag.
    fn clear_primary_selection(&mut self) {
        self.quest_id = None;
        self.quest_tracking = false;
        self.content = None;
        self.content_tracking = false;
        self.map_pin = None;
        self.map_pin_tracking = false;
        self.vignette = None;
        self.vignette_tracking = false;
    }
}

fn item_name(state: &mut LuaState) -> LuaResult<u32> {
    let (name, description) =
        some_or_return!(borrow_state(state)?.super_track.item_name.clone(), Ok(0));
    let name = create_string(state, &name);
    let description = create_string(state, &description);
    lua_values!(state, name, description)
}

fn quest_id(state: &mut LuaState) -> LuaResult<u32> {
    let quest = borrow_state(state)?.super_track.quest_id;
    // Documented-optional representation, not established native sentinel parity.
    lua_values!(state, quest.map_or(Val::Nil, |id| Val::Num(f64::from(id))))
}

fn push_pair(state: &mut LuaState, pair: Option<(i32, i32)>) -> LuaResult<u32> {
    let Some((kind, id)) = pair else { return Ok(0) };
    lua_values!(state, Val::Num(f64::from(kind)), Val::Num(f64::from(id)))
}

fn content(state: &mut LuaState) -> LuaResult<u32> {
    let pair = {
        let sim = borrow_state(state)?;
        let tracked = &sim.super_track;
        if tracked.content_tracking {
            tracked.content
        } else {
            None
        }
    };
    push_pair(state, pair)
}

fn map_pin(state: &mut LuaState) -> LuaResult<u32> {
    let pair = {
        let sim = borrow_state(state)?;
        let tracked = &sim.super_track;
        if tracked.map_pin_tracking {
            tracked.map_pin
        } else {
            None
        }
    };
    push_pair(state, pair)
}

fn vignette(state: &mut LuaState) -> LuaResult<u32> {
    let product = borrow_state(state)?.profile.source_family;
    let guid = borrow_state(state)?
        .super_track
        .vignette
        .as_ref()
        .filter(|guid| product != SourceFamily::Mainline || !guid.is_empty())
        .cloned();
    lua_values!(
        state,
        guid.map_or(Val::Nil, |guid| create_string(state, &guid))
    )
}

fn corpse(state: &mut LuaState) -> LuaResult<u32> {
    let is_tracking = borrow_state(state)?.super_track.corpse;
    lua_values!(state, Val::Bool(is_tracking))
}

/// Pre-existing simulator dispatch of SUPER_TRACKING_CHANGED; the native named-event
/// effect is UNKNOWN (R88j.5).
fn publish_change(state: &mut LuaState) -> LuaResult<u32> {
    crate::lua_api::frame::event(state, "SUPER_TRACKING_CHANGED", &[])?;
    super::navigation::update_frame(state)?;
    Ok(0)
}

fn set_quest(state: &mut LuaState) -> LuaResult<u32> {
    let product = borrow_state(state)?.profile.source_family;
    // R88j.8 verifies parsing and the changed-result path, but not sufficient
    // conditions across all validator routes. Keep existing ID acceptance.
    let id = if product == SourceFamily::Mainline {
        read_required_id(state, 1, QUEST_USAGE)?
    } else {
        supplied_id(state, 1)?
    };
    {
        let mut sim = borrow_state_mut(state)?;
        let tracked = &mut sim.super_track;
        let saved_id = tracked.quest_id.unwrap_or(0);
        // Equal results skip the Retail update, including its change helper.
        if saved_id == id && product == SourceFamily::Mainline {
            return Ok(0);
        }
        if saved_id != id {
            if id != 0 {
                tracked.clear_primary_selection();
            }
            tracked.quest_id = (id != 0).then_some(id);
            tracked.quest_tracking = id != 0;
        }
    }
    // Existing simulator policy for the quest consumer; native event UNKNOWN.
    publish_change(state)
}

fn set_map_pin(state: &mut LuaState) -> LuaResult<u32> {
    let product = borrow_state(state)?.profile.source_family;
    let kind = read_map_pin_kind(state)?;
    let id = read_required_id(state, 2, MAP_PIN_USAGE)?;
    let selection = (kind, id);
    let mut sim = borrow_state_mut(state)?;
    if sim.super_track.map_pin == Some(selection) || !map_pin_has_supplied_row(&sim, kind, id) {
        return Ok(0);
    }
    let tracked = &mut sim.super_track;
    tracked.clear_primary_selection();
    tracked.map_pin = Some(selection);
    tracked.map_pin_saved = selection;
    tracked.map_pin_tracking = true;
    drop(sim);
    if product == SourceFamily::Forever {
        return publish_change(state);
    }
    finish_setter_without_native_bridge()
}

fn map_pin_has_supplied_row(sim: &crate::lua_api::SimState, kind: i32, id: i32) -> bool {
    if id <= 0 {
        // Kind 1 requires a positive ID; table sentinel metadata is UNKNOWN.
        return false;
    }
    match kind {
        // INFERRED: original Retail POIButton uses selector 0 with IDs supplied
        // by the existing AreaPOI source. This does not identify a native DB2.
        0 => sim.gameplay.area_pois.contains_key(&id),
        1 => matches!(
            sim.data_provider.quest_exists(id as u32),
            crate::DataLookup::Found { .. }
        ),
        // UNKNOWN: no identified table inputs for these native validators.
        _ => false,
    }
}

fn set_vignette(state: &mut LuaState) -> LuaResult<u32> {
    let product = borrow_state(state)?.profile.source_family;
    let value = read_argument(state, 1, VIGNETTE_USAGE)?;
    let text = match value {
        Val::Num(number) => number.to_string(),
        Val::Str(_) => match val_to_string(state, value) {
            Some(text) => text,
            None => return Ok(0), // Unmodeled GUID input, not a known empty GUID.
        },
        _ => return Err(setter_argument_error(state, 1, VIGNETTE_USAGE)),
    };
    if product == SourceFamily::Forever {
        return set_forever_vignette(state, text);
    }
    clear_retail_vignette(state, text)
}

fn clear_retail_vignette(state: &mut LuaState, text: String) -> LuaResult<u32> {
    // Only the unambiguous empty representation is known here. Full GUID
    // grammar/opaque aliases and the nonzero object and record route are UNKNOWN.
    if !text.is_empty() {
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    let tracked = &mut sim.super_track;
    if tracked.vignette.as_deref().unwrap_or_default().is_empty() {
        return Ok(0);
    }
    tracked.vignette = Some(text);
    tracked.vignette_tracking = false;
    finish_setter_without_native_bridge()
}

// INFERRED for Camelot: selection requires a current supplied vignette record.
fn set_forever_vignette(state: &mut LuaState, guid: String) -> LuaResult<u32> {
    let mut sim = borrow_state_mut(state)?;
    if !guid.is_empty() && !sim.gameplay.vignettes.contains_key(&guid) {
        return Ok(0);
    }
    let tracked = &mut sim.super_track;
    if guid.is_empty() {
        tracked.vignette = None;
        tracked.vignette_tracking = false;
    } else {
        tracked.clear_primary_selection();
        tracked.vignette = Some(guid);
        tracked.vignette_tracking = true;
    }
    drop(sim);
    publish_change(state)
}

// R88j.8 calls a tracking-change helper after a committed change. Its native
// event/publication effects are UNKNOWN, so no guessed event is fired.
fn finish_setter_without_native_bridge() -> LuaResult<u32> {
    Ok(0)
}

fn read_argument(state: &LuaState, index: usize, usage: &str) -> LuaResult<Val> {
    let value = stack_val(state, index as i32);
    // AllowedWhenUntainted is the access mode available in the simulator.
    let value = lychee_lua_vm::table_security::unwrap_secret(state, value).map_err(|_| {
        setter_argument_error(
            state,
            index,
            &format!("{usage}. Secret values are only allowed during untainted execution for this argument."),
        )
    })?;
    if value.is_nil() {
        Err(setter_argument_error(state, index, usage))
    } else {
        Ok(value)
    }
}

fn setter_argument_error(state: &LuaState, index: usize, detail: &str) -> lychee_lua_vm::LuaError {
    if lychee_lua_vm::vm::debug_info::getfuncname(state, state.ci, &state.gc.string_arena).is_none()
    {
        return lychee_lua_vm::runtime_error(format!("bad argument #{index} ({detail})"));
    }
    lychee_lua_vm::stdlib::arg_error(state, index, detail)
}

fn numeric_argument(state: &LuaState, value: Val) -> Option<f64> {
    match value {
        Val::Num(number) => Some(number),
        Val::Str(handle) => {
            let text = state.gc.string_arena.get(handle)?;
            std::str::from_utf8(text.data()).ok()?.trim().parse().ok()
        }
        _ => None,
    }
}

fn signed_range_contains(number: f64) -> bool {
    (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&number)
}

fn read_required_id(state: &LuaState, index: usize, usage: &str) -> LuaResult<i32> {
    let value = read_argument(state, index, usage)?;
    numeric_argument(state, value)
        .filter(|number| signed_range_contains(*number))
        .map(|number| number.trunc() as i32)
        .ok_or_else(|| setter_argument_error(state, index, &format!("{SIGNED_ID_RANGE} - {usage}")))
}

fn read_map_pin_kind(state: &LuaState) -> LuaResult<i32> {
    let value = read_argument(state, 1, MAP_PIN_USAGE)?;
    let number = numeric_argument(state, value).unwrap_or(0.0);
    if !signed_range_contains(number) {
        return Err(lychee_lua_vm::runtime_error(format!(
            "integer overflow attempting to store {number:.6}"
        )));
    }
    let kind = number.trunc() as i32;
    if !(0..=4).contains(&kind) {
        return Err(setter_argument_error(state, 1, MAP_PIN_USAGE));
    }
    Ok(kind)
}

fn set_content(state: &mut LuaState) -> LuaResult<u32> {
    let pair = (supplied_id(state, 1)?, supplied_id(state, 2)?);
    {
        let mut sim = borrow_state_mut(state)?;
        let tracked = &mut sim.super_track;
        tracked.clear_primary_selection();
        tracked.content = Some(pair);
        tracked.content_saved = pair;
        tracked.content_tracking = true;
    }
    publish_change(state)
}

fn clear_content(state: &mut LuaState) -> LuaResult<u32> {
    {
        let mut sim = borrow_state_mut(state)?;
        sim.super_track.content_tracking = false;
        sim.super_track.content = None;
    }
    publish_change(state)
}

fn clear_map_pin(state: &mut LuaState) -> LuaResult<u32> {
    {
        let mut sim = borrow_state_mut(state)?;
        if sim.super_track.map_pin_tracking {
            sim.super_track.map_pin_tracking = false;
            sim.super_track.map_pin = None;
        }
    }
    publish_change(state)
}

fn clear_all(state: &mut LuaState) -> LuaResult<u32> {
    {
        let mut sim = borrow_state_mut(state)?;
        let content_saved = sim.super_track.content_saved;
        let map_pin_saved = sim.super_track.map_pin_saved;
        sim.super_track = SuperTrackState {
            content_saved,
            map_pin_saved,
            ..SuperTrackState::default()
        };
    }
    publish_change(state)
}

fn set_user_waypoint(state: &mut LuaState) -> LuaResult<u32> {
    let requested = read_user_waypoint_flag(state)?;
    let mut sim = borrow_state_mut(state)?;
    if sim.super_track.user_waypoint == requested {
        // UNKNOWN (R88i.3): the implementation uses the neutral zero-value seam.
        return Ok(0);
    }

    let waypoint_is_valid = sim.gameplay.user_waypoint.is_some();
    let should_track = requested && waypoint_is_valid;
    if should_track {
        // VERIFIED: clear the named flags and selections; corpse tracking is preserved.
        // The additional getterless native flag remains unmodeled.
        sim.super_track.clear_primary_selection();
    }
    sim.super_track.user_waypoint = should_track;
    // UNKNOWN (R88i.3): event dispatch is not proved; do not fire SUPER_TRACKING_CHANGED.
    Ok(0)
}

fn is_user_waypoint(state: &mut LuaState) -> LuaResult<u32> {
    let is_tracking = borrow_state(state)?.super_track.user_waypoint;
    state.push(Val::Bool(is_tracking));
    // UNKNOWN (R88i.3): the implementation uses one boolean as the neutral return seam.
    Ok(1)
}

fn read_user_waypoint_flag(state: &LuaState) -> LuaResult<bool> {
    let value = stack_val(state, 1);
    if lychee_lua_vm::table_security::is_secret_value(state, value)
        && !lychee_lua_vm::table_security::can_access_secrets(state)
    {
        return Err(user_waypoint_secret_argument_error());
    }
    let value = lychee_lua_vm::table_security::unwrap_secret(state, value)
        .map_err(|_| user_waypoint_secret_argument_error())?;
    if matches!(value, Val::Nil) {
        return Err(bad_argument(
            1,
            USER_WAYPOINT_SET_FUNCTION,
            USER_WAYPOINT_SET_USAGE,
        ));
    }
    Ok(!matches!(value, Val::Bool(false)))
}

fn user_waypoint_secret_argument_error() -> lychee_lua_vm::LuaError {
    bad_argument(
        1,
        USER_WAYPOINT_SET_FUNCTION,
        &format!(
            "{USER_WAYPOINT_SET_USAGE}. Secret values are only allowed during untainted execution for this argument."
        ),
    )
}
