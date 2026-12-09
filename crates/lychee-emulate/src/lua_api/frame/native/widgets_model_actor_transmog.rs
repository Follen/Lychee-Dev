// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/model/actor_transmog.rs, GPL-3.0-only).
use super::*;
const LAST_SLOT: usize = 19;
const RANGED_SLOT: usize = 18;

pub(super) fn slot_index(slot: usize) -> Option<usize> {
    (1..=LAST_SLOT).contains(&slot).then(|| slot - 1)
}

pub(super) fn row(state: &mut LuaState, values: [i32; 3]) -> LuaResult<Val> {
    let global = Val::Table(state.global);
    let util = table_get_static(state, global, "ItemUtil");
    let create = table_get_static(state, util, "CreateItemTransmogInfo");
    let args = values.map(|id| Val::Num(f64::from(id)));
    call_function_state(state, create, &args)
}

pub(super) fn preview_items(state: &LuaState, actor: u64) -> LuaResult<[[i32; 3]; LAST_SLOT]> {
    Ok(borrow_state(state)?
        .widgets
        .get(actor)
        .ok_or_else(|| runtime_error("unknown model actor"))?
        .model_state()
        .item_transmog)
}

pub(super) fn get_preview(state: &mut LuaState) -> LuaResult<u32> {
    let actor = frame_id_from_stack(state, 1)?;
    let slot = u32::from_stack(state, 2)? as usize;
    let Some(index) = slot_index(slot) else {
        return Ok(0);
    };
    let values = preview_items(state, actor)?[index];
    let value = row(state, values)?;
    state.push(value);
    Ok(1)
}

pub(super) fn get_preview_list(state: &mut LuaState) -> LuaResult<u32> {
    let actor = frame_id_from_stack(state, 1)?;
    let items = preview_items(state, actor)?;
    let array = create_table(state);
    let Val::Table(table) = array else {
        unreachable!()
    };
    for (index, values) in items.into_iter().enumerate() {
        let value = row(state, values)?;
        table_set_num(state, table, (index + 1) as f64, value);
    }
    state.push(array);
    Ok(1)
}

pub(super) fn read_preview_info(state: &mut LuaState) -> LuaResult<[i32; 3]> {
    let info = stack_val(state, 2);
    let mut ids = [0; 3];
    for (index, key) in ["appearanceID", "secondaryAppearanceID", "illusionID"]
        .into_iter()
        .enumerate()
    {
        let Val::Num(id) = table_get_static(state, info, key) else {
            return Err(runtime_error("expected ItemTransmogInfo"));
        };
        ids[index] = id as i32;
    }
    Ok(ids)
}

pub(super) fn set_preview(state: &mut LuaState) -> LuaResult<u32> {
    let actor = frame_id_from_stack(state, 1)?;
    let ids = read_preview_info(state)?;
    // Camelot Transmog.lua:1473–1486 uses nil specifically for ranged preview.
    let slot = Option::<u32>::from_stack(state, 3)?.map_or(RANGED_SLOT, |slot| slot as usize);
    let result = if let Some(index) = slot_index(slot) {
        update_preview(state, actor, index, ids)?;
        0 // ItemTryOnReason.Success (UIModelInfoSharedDocumentation.lua:13)
    } else {
        2
    }; // NotEquippable
    state.push(Val::Num(f64::from(result)));
    Ok(1)
}

pub(super) fn update_preview(
    state: &mut LuaState,
    actor: u64,
    index: usize,
    ids: [i32; 3],
) -> LuaResult<()> {
    let mut host = borrow_state_mut(state)?;
    let frame = host
        .widgets
        .get_mut_visual(actor)
        .ok_or_else(|| runtime_error("unknown model actor"))?;
    frame.model_state_mut().item_transmog[index] = ids;
    Ok(())
}

pub(super) fn undress_slot(state: &mut LuaState) -> LuaResult<u32> {
    let actor = frame_id_from_stack(state, 1)?;
    if let Some(index) = slot_index(u32::from_stack(state, 2)? as usize) {
        update_preview(state, actor, index, [0; 3])?;
    }
    Ok(0)
}

pub(super) fn get_sheathed(state: &mut LuaState) -> LuaResult<u32> {
    let actor = frame_id_from_stack(state, 1)?;
    let sheathed = borrow_state(state)?
        .widgets
        .get(actor)
        .is_some_and(|f| f.model_state().sheathed);
    state.push(Val::Bool(sheathed));
    Ok(1)
}

pub(super) fn set_sheathed(state: &mut LuaState) -> LuaResult<u32> {
    let actor = frame_id_from_stack(state, 1)?;
    let sheathed = bool::from_stack(state, 2)?;
    if let Some(frame) = borrow_state_mut(state)?.widgets.get_mut_visual(actor) {
        frame.model_state_mut().sheathed = sheathed;
    }
    Ok(0)
}

pub(super) fn set_sheathe_category(state: &mut LuaState) -> LuaResult<u32> {
    let actor = frame_id_from_stack(state, 1)?;
    let index = slot_index(u32::from_stack(state, 2)? as usize);
    let category = i32::from_stack(state, 3)?;
    if let (Some(index), Some(frame)) = (
        index,
        borrow_state_mut(state)?.widgets.get_mut_visual(actor),
    ) {
        frame.model_state_mut().sheathe_categories[index] = category;
    }
    Ok(0)
}
