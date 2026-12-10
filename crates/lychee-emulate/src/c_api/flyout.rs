// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_flyout.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::methods::{create_string, create_table, table_set};
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Clone, Debug, Default)]
pub struct SpellFlyoutInfo {
    pub name: String,
    pub description: String,
    pub is_known: bool,
    pub texture_id: Option<u32>,
    pub slots: Vec<SpellFlyoutSlot>,
}

#[derive(Clone, Debug, Default)]
pub struct SpellFlyoutSlot {
    pub spell_id: u32,
    pub override_spell_id: u32,
    pub is_known: bool,
    pub spell_name: Option<String>,
    pub spec_id: Option<i32>,
}

fn num_flyouts(state: &mut LuaState) -> LuaResult<u32> {
    let count = sim(state)?.gameplay.spell_flyout_order.len();
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn flyout_id(state: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1)?;
    let id = {
        let sim = sim(state)?;
        index
            .checked_sub(1)
            .and_then(|i| sim.gameplay.spell_flyout_order.get(i as usize))
            .copied()
    };
    let Some(id) = id else { return Ok(0) };
    state.push(Val::Num(f64::from(id)));
    Ok(1)
}

fn flyout_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let texture_id = sim(state)?
        .gameplay
        .spell_flyouts
        .get(&id)
        .and_then(|info| info.texture_id);
    let Some(texture_id) = texture_id else {
        return Ok(0);
    };
    state.push(Val::Num(f64::from(texture_id)));
    Ok(1)
}

fn flyout_info(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let info = sim(state)?.gameplay.spell_flyouts.get(&id).cloned();
    let Some(info) = info else { return Ok(0) };
    let row = create_table(state);
    state.push(row);
    let name = create_string(state, &info.name);
    table_set(state, row, "name", name);
    let description = create_string(state, &info.description);
    table_set(state, row, "description", description);
    table_set(state, row, "numSlots", Val::Num(info.slots.len() as f64));
    table_set(state, row, "isKnown", Val::Bool(info.is_known));
    Ok(1)
}

fn flyout_slot_info(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let index = u32::from_stack(state, 2)?;
    let slot = {
        let sim = sim(state)?;
        sim.gameplay
            .spell_flyouts
            .get(&id)
            .and_then(|info| {
                index
                    .checked_sub(1)
                    .and_then(|i| info.slots.get(i as usize))
            })
            .cloned()
    };
    let Some(slot) = slot else { return Ok(0) };
    push_slot(state, slot);
    Ok(1)
}

fn push_slot(state: &mut LuaState, slot: SpellFlyoutSlot) {
    let row = create_table(state);
    state.push(row);
    table_set(state, row, "spellID", Val::Num(f64::from(slot.spell_id)));
    table_set(
        state,
        row,
        "overrideSpellID",
        Val::Num(f64::from(slot.override_spell_id)),
    );
    table_set(state, row, "isKnown", Val::Bool(slot.is_known));
    if let Some(name) = slot.spell_name {
        let name = create_string(state, &name);
        table_set(state, row, "name", name);
    }
    if let Some(spec) = slot.spec_id {
        table_set(state, row, "specID", Val::Num(f64::from(spec)));
    }
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_Flyout",
        &[
            ("FlyoutHasSpell", |s| {
                let id = u32::from_stack(s, 1)?;
                let spell = u32::from_stack(s, 2)?;
                let has = sim(s)?
                    .gameplay
                    .spell_flyouts
                    .get(&id)
                    .map(|f| f.slots.iter().any(|slot| slot.spell_id == spell));
                if let Some(v) = has {
                    s.push(Val::Bool(v));
                    Ok(1)
                } else {
                    Ok(0)
                }
            }),
            ("GetFlyoutID", flyout_id),
            ("GetFlyoutInfo", flyout_info),
            ("GetFlyoutSlotInfo", flyout_slot_info),
            ("GetFlyoutTexture", flyout_texture),
            ("GetNumFlyouts", num_flyouts),
        ],
    )
}
