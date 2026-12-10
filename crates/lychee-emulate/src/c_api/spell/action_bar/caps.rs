// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_action_bar.rs, GPL-3.0-only).
use super::*;
fn required_spell_label(action_id: u32) -> Option<i32> {
    match action_id {
        1..=12 | 157..=168 => Some(6590),
        61..=72 => Some(6595),
        145..=156 => Some(6609),
        _ => None,
    }
}
fn spell_restriction(s: &mut LuaState) -> LuaResult<u32> {
    let spell = argument(s, 1, i32::MIN as f64, i32::MAX as f64)? as i32;
    let slot = argument(s, 2, 0., u32::MAX as f64)? as u32;
    if !(1..=408).contains(&slot) {
        return Ok(0);
    }
    let host = sim(s)?;
    let matches = host.gameplay.game_mode != Some(3)
        || spell != 0
            && required_spell_label(slot).is_none_or(|label| {
                host.gameplay
                    .action_bar
                    .spell_labels
                    .get(&spell)
                    .is_some_and(|labels| labels.contains(&label))
            });
    drop(host);
    matches.into_stack(s)
}
fn argument(s: &LuaState, index: i32, min: f64, max: f64) -> LuaResult<f64> {
    let value = stack_val(s, index);
    let marked = lychee_lua_vm::table_security::is_secret_value(s, value);
    let number = match unwrap_secret(s, value)? {
        Val::Num(n) => Some(n),
        v @ Val::Str(_) if !marked => {
            crate::lua_api::methods::val_to_string(s, v).and_then(|s| s.trim().parse().ok())
        }
        _ => None,
    };
    number.filter(|n| (min..=max).contains(n)).ok_or_else(|| {
        lychee_lua_vm::runtime_error(format!(
            "bad argument #{index} to SpellMatchesActionSpellTypeRestriction"
        ))
    })
}
fn is_interrupt(s: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(s, 1)?;
    let host = sim(s)?;
    let bar = &host.gameplay.action_bar;
    let yes=bar.slots.get(&id).is_some_and(|slot|matches!(slot.action,Action::Spell(id) if i32::try_from(id).ok().and_then(|id|bar.spell_labels.get(&id)).is_some_and(|labels|labels.contains(&5901))));
    drop(host);
    yes.into_stack(s)
}
fn keyring(s: &mut LuaState) -> LuaResult<u32> {
    let enabled = sim(s)?.gameplay.action_bar.keyring_ui_enabled;
    enabled.into_stack(s)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if sim(s)?.profile.source_family.is_mainline_family() {
        crate::c_api::register_namespace(
            s,
            "C_ActionBar",
            &[
                ("ShouldShowKeyring", keyring),
                ("IsInterruptAction", is_interrupt),
                ("SpellMatchesActionSpellTypeRestriction", spell_restriction),
            ],
        )?;
    }
    Ok(())
}
