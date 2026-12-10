// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_secrets.rs, GPL-3.0-only).
use crate::{
    DataLookup,
    bridge::{FromStack, IntoStack},
    lua_api::sim,
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
#[derive(Default)]
pub struct Secrecy {
    pub stats: bool,
    pub cooldowns: bool,
    pub auras: bool,
    pub hidden_unit_guids: std::collections::BTreeSet<String>,
    pub owned_unit_guids: std::collections::BTreeSet<String>,
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    if !sim(state)?.profile.source_family.is_mainline_family() {
        return Ok(());
    }
    super::register_namespace(
        state,
        "C_Secrets",
        &[
            ("HasSecretRestrictions", |s| {
                let v = sim(s)?.profile.caps.secret_values_12_0;
                v.into_stack(s)
            }),
            ("ShouldUnitSpellCastingBeSecret", casting),
            ("ShouldUnitStatsBeSecret", |s| {
                let restricted = sim(s)?.gameplay.secrecy.stats;
                restricted.into_stack(s)
            }),
            ("ShouldCooldownsBeSecret", |s| {
                let restricted = sim(s)?.gameplay.secrecy.cooldowns;
                restricted.into_stack(s)
            }),
            ("ShouldAurasBeSecret", |s| {
                let restricted = sim(s)?.gameplay.secrecy.auras;
                restricted.into_stack(s)
            }),
            ("ShouldUnitIdentityBeSecret", identity),
            ("GetSpellAuraSecrecy", aura),
        ],
    )
}
const SHOULD_UNIT_SPELL_CASTING_BE_SECRET_USAGE: &str =
    "Usage: local isSpellCastingSecret = C_Secrets.ShouldUnitSpellCastingBeSecret(unit)";

fn read_spell_casting_unit(state: &LuaState, position: i32) -> LuaResult<String> {
    let value = lychee_lua_vm::table_security::unwrap_secret(
        state,
        crate::bridge::stack_val(state, position),
    )?;
    match value {
        Val::Str(_) => crate::lua_api::methods::val_to_string(state, value),
        Val::Num(_) => Some(value.to_string()),
        _ => None,
    }
    .ok_or_else(|| lychee_lua_vm::runtime_error(SHOULD_UNIT_SPELL_CASTING_BE_SECRET_USAGE))
}
fn casting(s: &mut LuaState) -> LuaResult<u32> {
    let token = read_spell_casting_unit(s, 1)?;
    let st = sim(s)?;
    let guid = st.world.units.get(&token).map(|u| &u.guid).or_else(|| {
        (token == "target")
            .then_some(st.world.target_guid.as_ref())
            .flatten()
    });
    let secret = guid.is_none_or(|id| {
        !st.gameplay.secrecy.owned_unit_guids.contains(id)
            && !st.world.units.get("player").is_some_and(|p| &p.guid == id)
    });
    drop(st);
    secret.into_stack(s)
}
fn identity(s: &mut LuaState) -> LuaResult<u32> {
    let token = read_spell_casting_unit(s, 1)?;
    let st = sim(s)?;
    let secret = st
        .world
        .units
        .get(&token)
        .is_some_and(|u| st.gameplay.secrecy.hidden_unit_guids.contains(&u.guid));
    drop(st);
    secret.into_stack(s)
}
fn aura(s: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(s, 1)?;
    let mask = sim(s)?.data_provider.spell_aura_secrecy_mask(id);
    let value = match mask {
        DataLookup::Found { value, .. } if value & 0x0200_0000 != 0 => 1,
        DataLookup::Found { value, .. } if value & 0x0400_0000 != 0 => 0,
        _ => 2,
    };
    value.into_stack(s)
}
