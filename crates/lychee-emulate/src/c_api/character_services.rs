use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{encoding::json_to_lua_value, sim},
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
use std::collections::BTreeMap;

#[derive(Debug, Default)]
pub struct CharacterServices {
    pub characters_by_realm: BTreeMap<u32, Vec<serde_json::Value>>,
    pub vas_realms: BTreeMap<String, u32>,
    pub realm_category: u32,
    pub trial_logout: Option<f64>,
    pub required_boost_available: bool,
    pub active_upgrade_type: Option<i32>,
    pub active_trial_type: Option<i32>,
    pub boost_display: BTreeMap<i32, serde_json::Value>,
}

pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_StoreSecure",
        &[
            ("GetCurrentRealmCategory", |s| {
                if !lychee_lua_vm::api::state_is_secure(s) {
                    return Ok(0);
                }
                let v = sim(s)?.gameplay.services.realm_category;
                v.into_stack(s)
            }),
            ("GetCharactersForRealm", |s| {
                if !lychee_lua_vm::api::state_is_secure(s) {
                    return Ok(0);
                }
                let realm = Option::<u32>::from_stack(s, 1)?.unwrap_or_default();
                let guild_only = Option::<bool>::from_stack(s, 2)?.unwrap_or(false);
                let mut rows = sim(s)?
                    .gameplay
                    .services
                    .characters_by_realm
                    .get(&realm)
                    .cloned()
                    .unwrap_or_default();
                if guild_only {
                    rows.retain(|r| r.get("isGuildMaster").and_then(|v| v.as_bool()) == Some(true));
                }
                json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
            }),
            ("GetVASRealmList", |s| {
                if !lychee_lua_vm::api::state_is_secure(s) {
                    return Ok(0);
                }
                let h = sim(s)?;
                let services = &h.gameplay.services;
                let rows=services.vas_realms.iter().map(|(name,address)|serde_json::json!({"realmName":name,"virtualRealmAddress":address,"characterCount":services.characters_by_realm.get(address).map_or(0,Vec::len)})).collect();
                drop(h);
                json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
            }),
        ],
    )?;
    if !sim(s)?.profile.source_family.is_mainline_family() {
        return Ok(());
    }
    super::register_namespace(
        s,
        "C_ClassTrial",
        &[
            ("IsClassTrialCharacter", |s| {
                let trial = sim(s)?.gameplay.services.trial_logout.is_some();
                trial.into_stack(s)
            }),
            ("GetClassTrialLogoutTimeSeconds", |s| {
                let time = sim(s)?.gameplay.services.trial_logout.unwrap_or_default();
                time.into_stack(s)
            }),
        ],
    )?;
    super::register_namespace(
        s,
        "C_CharacterServices",
        &[
            ("GetActiveCharacterUpgradeBoostType", |s| {
                let id = sim(s)?.gameplay.services.active_upgrade_type;
                id.into_stack(s)
            }),
            ("GetActiveClassTrialBoostType", |s| {
                let id = sim(s)?.gameplay.services.active_trial_type;
                id.into_stack(s)
            }),
            ("HasRequiredBoostForClassTrial", |s| {
                if !lychee_lua_vm::api::state_is_secure(s) {
                    return Ok(0);
                }
                let available = sim(s)?.gameplay.services.required_boost_available;
                available.into_stack(s)
            }),
            ("GetCharacterServiceDisplayData", |s| {
                if !lychee_lua_vm::api::state_is_secure(s) {
                    return Ok(0);
                }
                let id = i32::from_stack(s, 1)?;
                let display = sim(s)?.gameplay.services.boost_display.get(&id).cloned().unwrap_or_else(||
                serde_json::json!({"flowTitle":"Character Upgrade","popupInfo":{"textureKit":"characterupdate"}}));
                json_to_lua_value(s, display).into_stack(s)
            }),
        ],
    )
}
