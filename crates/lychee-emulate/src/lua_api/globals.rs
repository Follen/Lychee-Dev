// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/mod.rs, GPL-3.0-only).
use super::{sim, sim_mut};
use crate::{
    DataLookup,
    bridge::{FromStack, IntoStack, stack_val, table_set_rust_fn},
    lua_api::{encoding::json_to_lua_value, methods::*},
};
use lychee_lua_vm::{Lua, LuaApiMut, LuaResult, RustFn, Val, runtime_error, vm::state::LuaState};

/// Install the listed handlers in order, preserving each global's Lua debug name.
macro_rules! globals_table {
    ($lua:ident; $($name:ident => $handler:expr),+ $(,)?) => {{
        let entries: &[(&str, lychee_lua_vm::RustFn)] = &[$((stringify!($name), $handler)),+];
        entries.iter().try_for_each(|&(name, handler)| $lua.register_function(name, handler))
    }};
}

macro_rules! sim_global_get {
    (|$host:ident| $value:expr) => {
        |state| {
            let value = {
                let $host = $crate::lua_api::sim(state)?;
                $value
            };
            $crate::bridge::IntoStack::into_stack(value, state)
        }
    };
}

macro_rules! sim_global_set {
    ($($field:ident).+, $ty:ty) => {
        |state| {
            let value = <$ty as $crate::bridge::FromStack>::from_stack(state, 1)?;
            $crate::lua_api::sim_mut(state)?.$($field).+ = value;
            Ok(0)
        }
    };
}

pub(crate) mod bindings;
pub(crate) mod cast;
pub(crate) mod character;
pub(crate) mod chat_windows;
mod cmd_option;
pub(crate) mod combat_stats;
pub(crate) mod companions;
pub(crate) mod cursor;
mod diagnostics;
mod expansion;
pub(crate) mod group;
pub(crate) mod guild_control;
pub(crate) mod guild_roster;
pub(crate) mod honor;
pub(crate) mod instance;
pub(crate) mod inventory;
pub(crate) mod languages;
mod locale_info;
mod math;
pub(crate) mod merchant;
pub(crate) mod pet_bar;
pub(crate) mod pet_stats;
pub(crate) mod player_observations;
mod portraits;
mod secure_copy;
pub(crate) mod shapeshift;
mod social_probes;
mod strings;
pub(crate) mod totems;
mod unit_identity;
pub(crate) mod unit_status;
pub(crate) mod vehicle;
pub(crate) mod xp;
fn register_constants(state: &mut LuaState) -> LuaResult<u32> {
    registry_set(state, "framexml.static_constants", stack_val(state, 1));
    Ok(0)
}
fn lua_error(state: &mut LuaState) -> LuaResult<u32> {
    let error = String::from_stack(state, 1)?;
    sim_mut(state)?.lua_errors.push(error);
    Ok(0)
}
fn query(state: &mut LuaState) -> LuaResult<u32> {
    let api = String::from_stack(state, 1)?;
    let key = val_to_string(state, stack_val(state, 2)).unwrap_or_default();
    sim_mut(state)?.coverage.emulated_apis_called += 1;
    let s = sim(state)?;
    let data = &*s.data_provider;
    let result = match api.as_str() {
        "LocalizedClassList" => {
            let female = Option::<bool>::from_stack(state, 2)?.unwrap_or(false);
            let names = data.localized_classes(female);
            drop(s);
            let DataLookup::Found { value, .. } = names else {
                return Err(runtime_error("ChrClasses projection unavailable"));
            };
            let names = create_table(state);
            for (token, name) in value {
                let text = create_string(state, &name);
                table_set(state, names, &token, text);
            }
            return names.into_stack(state);
        }
        "IsWindowsClient" => Val::Bool(true),
        "IsMacClient" => Val::Bool(false),
        "GetAccountExpansionLevel" => Val::Num(
            s.gameplay
                .account
                .expansion_level
                .unwrap_or_else(|| s.profile.source_family.expansion_level())
                .into(),
        ),
        "GetExpansionLevel" | "GetServerExpansionLevel" | "GetClientDisplayExpansionLevel" => {
            Val::Num(s.profile.source_family.expansion_level().into())
        }
        "GetZoneText" | "GetRealZoneText" | "GetSubZoneText" | "GetMinimapZoneText" => {
            let name = if api == "GetSubZoneText"
                || (api == "GetMinimapZoneText" && !s.world.subzone_name.is_empty())
            {
                &s.world.subzone_name
            } else {
                &s.world.zone_name
            }
            .clone();
            drop(s);
            return name.into_stack(state);
        }
        "GetScreenWidth" => Val::Num(s.viewport.width.into()),
        "GetScreenHeight" => Val::Num(s.viewport.height.into()),
        "IsLoggedIn" => Val::Bool(s.started),
        "IsEncounterInProgress" => Val::Bool(s.encounter_active),
        "GetTime" | "GetTimePreciseSec" => Val::Num(s.clock.seconds()),
        "debugprofilestop" => Val::Num(s.clock.seconds() * 1000.),
        "InCombatLockdown" => Val::Bool(s.world.in_combat),
        "GetLocale" => {
            let v = s.profile.locale.clone();
            drop(s);
            return v.into_stack(state);
        }
        "GetBuildInfo" => {
            let p = s.profile.clone();
            drop(s);
            return (
                p.build_version,
                p.build_number.to_string(),
                String::new(),
                p.interface_version as i32,
            )
                .into_stack(state);
        }
        "GetInventoryItemID" => {
            let slot = u32::try_from(i32::from_stack(state, 3)?).ok();
            let id = slot
                .and_then(|slot| s.equipment.get(&key).and_then(|slots| slots.get(&slot)))
                .copied();
            drop(s);
            return id.into_stack(state);
        }
        "GetQuestUiMapID" => {
            let id = u32::from_stack(state, 2)?;
            let lookup = data.quest_ui_map(id);
            let value = match lookup {
                DataLookup::Found { value, .. } => Some(value),
                _ => None,
            };
            drop(s);
            return value.into_stack(state);
        }
        "BreakUpLargeNumbers" => {
            let n = f64::from_stack(state, 2)?;
            let v = s.intl_provider.format_number(&s.profile.locale, n);
            drop(s);
            return v.into_stack(state);
        }
        "UnitExists" => Val::Bool(unit_identity::unit(&s, &key).is_some()),
        "UnitName" | "UnitGUID" | "UnitHealth" | "UnitHealthMax" | "UnitPower" | "UnitPowerMax"
        | "UnitLevel" | "UnitClass" => {
            let Some(unit) = unit_identity::unit(&s, &key) else {
                if matches!(
                    api.as_str(),
                    "UnitHealth" | "UnitHealthMax" | "UnitPower" | "UnitPowerMax"
                ) {
                    drop(s);
                    return 0u32.into_stack(state);
                }
                return Ok(0);
            };
            match api.as_str() {
                "UnitName" | "UnitGUID" | "UnitClass" => {
                    let v = match api.as_str() {
                        "UnitName" => &unit.name,
                        "UnitGUID" => &unit.guid,
                        _ => &unit.class_file,
                    }
                    .clone();
                    drop(s);
                    if api == "UnitClass" {
                        let id = crate::c_api::specialization::CLASS_FILES
                            .iter()
                            .position(|&token| token == v)
                            .map(|n| n as u32 + 1);
                        return (v.clone(), v, id).into_stack(state);
                    }
                    return v.into_stack(state);
                }
                "UnitHealth" => Val::Num(unit.health as f64),
                "UnitHealthMax" => Val::Num(unit.max_health as f64),
                "UnitPower" => Val::Num(unit.power as f64),
                "UnitPowerMax" => Val::Num(unit.max_power as f64),
                _ => Val::Num(unit.level.into()),
            }
        }
        _ => return Err(runtime_error("unknown engine query")),
    };
    let hide = s.profile.caps.secret_values_12_0
        && s.gameplay.secrecy.stats
        && matches!(
            api.as_str(),
            "UnitHealth" | "UnitHealthMax" | "UnitPower" | "UnitPowerMax"
        );
    drop(s);
    if hide {
        return lychee_lua_vm::table_security::wrap_secret(state, result)?.into_stack(state);
    }
    result.into_stack(state)
}
pub(crate) fn install(lua: &mut Lua) -> LuaResult<()> {
    diagnostics::install(lua)?;
    lua.register_function("StoreSecureReference", |s| {
        if lychee_lua_vm::api::state_is_secure(s) {
            let name = String::from_stack(s, 1)?;
            let references = registry_table_or_create(s, "blizzard.secure_references");
            table_set(s, references, &name, stack_val(s, 2));
        }
        Ok(0)
    })?;
    math::register_all(lua)?;
    character::install(lua)?;
    combat_stats::install(lua)?;
    cursor::install(lua)?;
    guild_control::install(lua)?;
    {
        use crate::c_api::quest::portrait;
        let family = sim(lua.state_mut())?.profile.source_family;
        if family.is_mainline_family() {
            lua.register_function("securecopy", secure_copy::securecopy)?;
        }
        if !family.is_mainline_family() {
            crate::c_api::quest::log::install_legacy(lua)?;
            lua.register_function("GetQuestLogPortraitGiver", portrait::get_portrait)?;
        }
        lua.register_function("QuestLogShouldShowPortrait", portrait::should_show)?;
        if family == crate::SourceFamily::Forever {
            lua.register_function("GetQuestPortraitGiver", portrait::get_offer_portrait)?;
        }
    }
    honor::install(lua)?;
    social_probes::install(lua)?;
    guild_roster::install(lua)?;
    group::install(lua)?;
    instance::install(lua)?;
    player_observations::install(lua)?;
    chat_windows::install(lua)?;
    languages::install(lua)?;
    locale_info::install(lua)?;
    merchant::install(lua)?;
    companions::install(lua)?;
    shapeshift::install(lua)?;
    pet_stats::install(lua)?;
    vehicle::install(lua)?;
    pet_bar::install(lua)?;
    unit_identity::install(lua)?;
    unit_status::install(lua)?;
    totems::install(lua)?;
    portraits::install(lua)?;
    inventory::install(lua)?;
    lua.register_function("GetSendMailPrice", |s| {
        let attachments = sim(s)?.gameplay.mail_attachments.len();
        (30 * attachments.max(1) as u32).into_stack(s)
    })?;
    lua.register_function("GetMoney", |s| {
        let amount = sim(s)?.gameplay.inventory.money;
        (amount as f64).into_stack(s)
    })?;
    bindings::install(lua)?;
    cursor::install_modifier_keys(lua)?;
    cmd_option::install(lua)?;
    expansion::install(lua)?;
    cast::install(lua)?;
    expansion::install_account(lua)?;
    xp::install(lua)?;
    lua.register_function("strsplit", strings::strsplit)?;
    lua.register_function("strsplittable", strings::strsplittable)?;
    lua.register_function("strjoin", strings::strjoin)?;
    lua.register_function("strtrim", strings::strtrim)?;
    lua.register_function("strconcat", strings::strconcat)?;
    lua.register_function("strlenutf8", strings::strlenutf8)?;
    lua.register_function("nop", |_| Ok(0))?;
    lua.register_function("GetInventorySlotInfo", inventory::slot_info)?;
    lua.register_function("EnumerateFrames", crate::c_api::ui::enumerate_frames)?;
    lua.register_function("GetRealmName", |s| "EmulatedRealm".into_stack(s))?;
    lua.register_function("GetRealmID", |s| 1_u32.into_stack(s))?;
    lua.register_function("SupportsClipCursor", |s| false.into_stack(s))?;
    lua.register_function("GetTutorialsEnabled", |s| false.into_stack(s))?;
    lua.register_function("SaveBindings", |_| Ok(0))?;
    lua.register_function("LoadBindings", |_| Ok(0))?;
    lua.register_function("GetTasksTable", |s| {
        let ids: Vec<i32> = sim(s)?
            .gameplay
            .quest_log
            .entries
            .iter()
            .filter_map(|e| e.is_task.then_some(e.quest_id).flatten())
            .collect();
        json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
    })?;
    lua.register_function("GetProfessions", |s| {
        let prof1 = sim(s)?.gameplay.economy.trade_skill_open;
        prof1.into_stack(s)?;
        for _ in 0..4 {
            s.push(Val::Nil);
        }
        Ok(5)
    })?;
    lua.register_function("IsGMClient", |s| false.into_stack(s))?;
    {
        let mut host = sim_mut(lua.state_mut())?;
        host.cvars.register("softTargetInteract", "1");
        host.cvars
            .register("softTargetInteractionTutorialTotalInteractions", "0");
    }
    lua.register_function("ClearTarget", |s| {
        let had = sim_mut(s)?.world.target_guid.take().is_some();
        if had {
            let _ = crate::lua_api::frame::event(s, "PLAYER_TARGET_CHANGED", &[]);
        }
        had.into_stack(s)
    })?;
    lua.register_function("SetUIVisibility", |s| {
        let visible = Option::<bool>::from_stack(s, 1)?.unwrap_or(true);
        let id = sim(s)?.widgets.get_id_by_name("UIParent");
        if let Some(id) = id {
            let mut host = sim_mut(s)?;
            host.widgets.set_visible(id, visible);
        }
        Ok(0)
    })?;
    let set = lua.get_global_val("setfenv");
    registry_set(lua.state_mut(), "engine.setfenv", set);
    let catalog = sim(lua.state_mut())?.catalog.clone();
    for (name, data) in [("Enum", &catalog.enums), ("Constants", &catalog.constants)] {
        let value = json_to_lua_value(
            lua.state_mut(),
            serde_json::to_value(data).map_err(|_| runtime_error("invalid constants"))?,
        );
        lua.set_global_val(name, value)?;
    }
    if let Val::Table(table) = lua.get_global_val("table") {
        table_set_rust_fn(lua.state_mut(), table, "create", |s| {
            let hint = |i| {
                Option::<u32>::from_stack(s, i).map(|n| n.unwrap_or_default().min(4096) as usize)
            };
            let t = lychee_lua_vm::vm::table::Table::with_sizes(hint(1)?, hint(2)?);
            let v = Val::Table(s.gc.alloc_table(t));
            v.into_stack(s)
        })?;
    }
    lua.exec_bytes(
        include_bytes!(concat!(env!("OUT_DIR"), "/enums.luac")),
        "=(string)",
    )?;
    let strings = sim(lua.state_mut())?.data_provider.all_global_strings();
    if let DataLookup::Found { value, .. } = strings {
        for (key, text) in value {
            let decoded = unescape_global_string(&text);
            let value = create_string(lua.state_mut(), &decoded);
            lua.set_global_val(&key, value)?;
        }
    }
    let host = lua.create_table();
    registry_set(
        lua.state_mut(),
        "engine.globals.host",
        Val::Table(host.gc_ref()),
    );
    for (name, f) in [
        ("query", query as RustFn),
        ("globalString", |s| {
            let key = String::from_stack(s, 1)?;
            let value = match sim(s)?.data_provider.global_string(&key) {
                DataLookup::Found { value, .. } => {
                    Some(unescape_global_string(&value).into_owned())
                }
                _ => None,
            };
            value.into_stack(s)
        }),
        ("luaError", lua_error),
        ("print", |s| {
            let line = String::from_stack(s, 1)?;
            sim_mut(s)?.prints.push(line);
            Ok(0)
        }),
        ("registerConstants", register_constants),
        ("eventContainerInvoker", |s| {
            let invoker = crate::c_api::timer::function_containers::function_container_data(
                s,
                stack_val(s, 1),
            )
            .map(|_| {
                let bridge = registry_get(s, "__wow_function_containers");
                table_get(s, bridge, "invoke")
            });
            invoker.unwrap_or(Val::Nil).into_stack(s)
        }),
    ] {
        table_set_rust_fn(lua.state_mut(), host.gc_ref(), name, f)?;
    }
    let offline = sim(lua.state_mut())?.boot_mode == crate::BlizzardBootMode::OfflineMinimal;
    table_set(
        lua.state_mut(),
        Val::Table(host.gc_ref()),
        "offline",
        Val::Bool(offline),
    );
    let boot = lua.load_bytes(
        include_bytes!(concat!(env!("OUT_DIR"), "/globals.luac")),
        "@engine/globals.lua",
    )?;
    let result = lua.call_function(&boot, &[Val::Table(host.gc_ref())])?;
    registry_set(lua.state_mut(), "engine.globals.host", Val::Nil);
    for (key, val) in ["slash.dispatch", "event.callbacks"]
        .into_iter()
        .zip(result)
    {
        registry_set(lua.state_mut(), key, val);
    }
    Ok(())
}

/// Decode Lua-style escapes stored in `GlobalStrings.db2` (such as `\32`, `\n`, `\"`, `\\`)
/// while preserving literal single backslashes inside texture paths like `Interface\Common\spacer`.
fn unescape_global_string(raw: &str) -> std::borrow::Cow<'_, str> {
    if !raw.contains('\\') {
        return std::borrow::Cow::Borrowed(raw);
    }
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'\\' => {
                    out.push('\\');
                    i += 2;
                    continue;
                }
                b'n' => {
                    out.push('\n');
                    i += 2;
                    continue;
                }
                b'r' => {
                    out.push('\r');
                    i += 2;
                    continue;
                }
                b't' => {
                    out.push('\t');
                    i += 2;
                    continue;
                }
                b'"' => {
                    out.push('"');
                    i += 2;
                    continue;
                }
                b'\'' => {
                    out.push('\'');
                    i += 2;
                    continue;
                }
                b'0'..=b'9' => {
                    let mut value: u32 = 0;
                    let mut consumed = 0;
                    while consumed < 3 && i + 1 + consumed < bytes.len() {
                        let d = bytes[i + 1 + consumed];
                        if !d.is_ascii_digit() {
                            break;
                        }
                        let next = value * 10 + u32::from(d - b'0');
                        if next > 127 {
                            break;
                        }
                        value = next;
                        consumed += 1;
                    }
                    if consumed > 0 {
                        out.push(value as u8 as char);
                        i += 1 + consumed;
                        continue;
                    }
                }
                _ => {}
            }
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    std::borrow::Cow::Owned(out)
}

#[cfg(test)]
mod unescape_tests {
    use super::unescape_global_string;

    #[test]
    fn decodes_global_string_lua_escapes_and_preserves_paths() {
        assert_eq!(unescape_global_string("说：\\32"), "说： ");
        assert_eq!(
            unescape_global_string("第一行\\n第二行\\\"引用\\\"\\\\斜杠"),
            "第一行\n第二行\"引用\"\\斜杠"
        );
        assert_eq!(
            unescape_global_string("|TInterface\\Common\\spacer:12:11:-1:-1|t"),
            "|TInterface\\Common\\spacer:12:11:-1:-1|t"
        );
        assert_eq!(
            unescape_global_string("|TInterface\\\\FriendsFrame\\\\UI-Toast.tga:16:16|t"),
            "|TInterface\\FriendsFrame\\UI-Toast.tga:16:16|t"
        );
    }
}
