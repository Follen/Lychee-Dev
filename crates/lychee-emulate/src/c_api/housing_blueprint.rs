// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_housing.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::methods::create_string;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

const BLUEPRINT_CODE_PREFIX: &str = "wow-ui-sim:blueprint:";

const ROOM_BLUEPRINT_CODE_PREFIX: &str = "wow-ui-sim:room-blueprint:";

const BLUEPRINT_TYPE_HOUSE: i32 = 1;

const BLUEPRINT_TYPE_ROOM: i32 = 2;

const BLUEPRINT_TYPE_INTERIOR: i32 = 3;

const BLUEPRINT_TYPE_EXTERIOR: i32 = 4;

fn is_inside_owned_house_or_plot(state: &mut LuaState) -> LuaResult<u32> {
    let is_inside = {
        let sim = sim(state)?;
        sim.gameplay.housing.inside_owned_house || sim.gameplay.housing.inside_owned_plot
    };
    state.push(Val::Bool(is_inside));
    Ok(1)
}

fn can_import_type_from_current_location(state: &mut LuaState) -> LuaResult<u32> {
    is_inside_owned_house_or_plot(state)
}

fn delete_blueprint(state: &mut LuaState) -> LuaResult<u32> {
    let blueprint_id = Option::<String>::from_stack(state, 1)?;
    sim_mut(state)?.gameplay.housing.last_deleted_blueprint_id = blueprint_id;
    Ok(0)
}

fn export_blueprint(state: &mut LuaState) -> LuaResult<u32> {
    let blueprint_id = string_arg_or_empty(state, 1)?;
    sim_mut(state)?.gameplay.housing.last_exported_blueprint_id = Some(blueprint_id.clone());
    push_string(state, &blueprint_code(BLUEPRINT_CODE_PREFIX, &blueprint_id));
    Ok(1)
}

fn export_room_blueprint(state: &mut LuaState) -> LuaResult<u32> {
    let blueprint_id = string_arg_or_empty(state, 1)?;
    sim_mut(state)?
        .gameplay
        .housing
        .last_exported_room_blueprint_id = Some(blueprint_id.clone());
    push_string(
        state,
        &blueprint_code(ROOM_BLUEPRINT_CODE_PREFIX, &blueprint_id),
    );
    Ok(1)
}

fn get_blueprint_hyperlink(state: &mut LuaState) -> LuaResult<u32> {
    let code = Option::<String>::from_stack(state, 1)?;
    match code.filter(|code| is_valid_share_code(code)) {
        Some(code) => push_string(
            state,
            &format!("|Hhousingblueprint:{code}|h[Housing Blueprint]|h"),
        ),
        None => state.push(Val::Nil),
    }
    Ok(1)
}

fn get_blueprint_type_for_code(state: &mut LuaState) -> LuaResult<u32> {
    let blueprint_type =
        Option::<String>::from_stack(state, 1)?.and_then(|code| blueprint_type_for_code(&code));
    match blueprint_type {
        Some(blueprint_type) => state.push(Val::Num(f64::from(blueprint_type))),
        None => state.push(Val::Nil),
    }
    Ok(1)
}

fn import_blueprint(state: &mut LuaState) -> LuaResult<u32> {
    let code = Option::<String>::from_stack(state, 1)?.filter(|code| is_valid_share_code(code));
    sim_mut(state)?
        .gameplay
        .housing
        .last_imported_blueprint_code = code;
    Ok(0)
}

fn is_share_code_valid(state: &mut LuaState) -> LuaResult<u32> {
    let valid =
        Option::<String>::from_stack(state, 1)?.is_some_and(|code| is_valid_share_code(&code));
    state.push(Val::Bool(valid));
    Ok(1)
}

fn rename_blueprint(state: &mut LuaState) -> LuaResult<u32> {
    let blueprint_id = string_arg_or_empty(state, 1)?;
    let name = string_arg_or_empty(state, 2)?;
    sim_mut(state)?.gameplay.housing.last_renamed_blueprint = Some((blueprint_id, name));
    Ok(0)
}

fn request_blueprint_collection(state: &mut LuaState) -> LuaResult<u32> {
    sim_mut(state)?
        .gameplay
        .housing
        .requested_blueprint_collection = true;
    Ok(0)
}

fn request_blueprint_contents(state: &mut LuaState) -> LuaResult<u32> {
    sim_mut(state)?
        .gameplay
        .housing
        .last_requested_blueprint_contents_id = Option::<String>::from_stack(state, 1)?;
    Ok(0)
}

fn request_blueprint_contents_for_context(state: &mut LuaState) -> LuaResult<u32> {
    sim_mut(state)?
        .gameplay
        .housing
        .requested_blueprint_context_contents = true;
    Ok(0)
}

fn start_import_room_blueprint(state: &mut LuaState) -> LuaResult<u32> {
    let code =
        Option::<String>::from_stack(state, 1)?.filter(|code| is_valid_room_blueprint_code(code));
    sim_mut(state)?
        .gameplay
        .housing
        .last_imported_room_blueprint_code = code;
    Ok(0)
}

fn get_export_availability(state: &mut LuaState) -> LuaResult<u32> {
    let availability = { sim(state)?.gameplay.housing.blueprint_export_availability };
    state.push(Val::Num(f64::from(availability)));
    Ok(1)
}

fn get_feature_availability(state: &mut LuaState) -> LuaResult<u32> {
    let availability = { sim(state)?.gameplay.housing.blueprint_feature_availability };
    state.push(Val::Num(f64::from(availability)));
    Ok(1)
}

fn get_import_availability(state: &mut LuaState) -> LuaResult<u32> {
    let availability = { sim(state)?.gameplay.housing.blueprint_import_availability };
    state.push(Val::Num(f64::from(availability)));
    Ok(1)
}

fn can_export_room(state: &mut LuaState) -> LuaResult<u32> {
    let can_export = room_arg(state).is_some_and(|room| {
        sim(state).is_ok_and(|sim| {
            sim.gameplay.housing.inside_owned_house
                && sim.gameplay.housing.base_room_floors.contains_key(&room)
                && sim.gameplay.housing.base_room != Some(room)
        })
    });
    state.push(Val::Bool(can_export));
    Ok(1)
}

fn can_export_type_from_current_location(state: &mut LuaState) -> LuaResult<u32> {
    let blueprint_type = Option::<i32>::from_stack(state, 1)?;
    let location_valid = {
        let housing = &sim(state)?.gameplay.housing;

        match blueprint_type {
            Some(BLUEPRINT_TYPE_HOUSE) => housing.inside_owned_house || housing.inside_owned_plot,
            Some(BLUEPRINT_TYPE_ROOM) => {
                housing.inside_owned_house && housing.room_player_is_in.is_some()
            }
            Some(BLUEPRINT_TYPE_INTERIOR) => housing.inside_owned_house,
            Some(BLUEPRINT_TYPE_EXTERIOR) => housing.inside_owned_plot,
            _ => false,
        }
    };
    state.push(Val::Bool(location_valid));
    Ok(1)
}

fn update_blueprint_string_from_input(state: &mut LuaState) -> LuaResult<u32> {
    let input = string_arg_or_empty(state, 1)?;

    let code = share_code_from_input(&input);
    if code.is_empty() {
        return Ok(0);
    }
    push_string(state, code);
    Ok(1)
}

fn share_code_from_input(input: &str) -> &str {
    let trimmed = input.trim();
    trimmed
        .split_once("|Hhousingblueprint:")
        .and_then(|(_, link)| link.split_once("|h"))
        .map_or(trimmed, |(code, _)| code)
}

fn room_arg(state: &LuaState) -> Option<i32> {
    match crate::bridge::stack_val(state, 1) {
        Val::Num(room) if room.fract() == 0.0 => Some(room as i32),
        _ => None,
    }
}

fn string_arg_or_empty(state: &mut LuaState, index: i32) -> LuaResult<String> {
    Ok(Option::<String>::from_stack(state, index)?.unwrap_or_default())
}

fn push_string(state: &mut LuaState, value: &str) {
    let value = create_string(state, value);
    state.push(value);
}

fn blueprint_code(prefix: &str, blueprint_id: &str) -> String {
    format!("{prefix}{blueprint_id}")
}

fn is_valid_share_code(code: &str) -> bool {
    blueprint_type_for_code(code).is_some()
}

fn is_valid_room_blueprint_code(code: &str) -> bool {
    code.strip_prefix(ROOM_BLUEPRINT_CODE_PREFIX)
        .is_some_and(|id| !id.is_empty())
}

fn blueprint_type_for_code(code: &str) -> Option<i32> {
    if code
        .strip_prefix(BLUEPRINT_CODE_PREFIX)
        .is_some_and(|id| !id.is_empty())
    {
        Some(BLUEPRINT_TYPE_HOUSE)
    } else if is_valid_room_blueprint_code(code) {
        Some(BLUEPRINT_TYPE_ROOM)
    } else {
        None
    }
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_HousingBlueprint",
        &[
            (
                "CanImportTypeFromCurrentLocation",
                can_import_type_from_current_location,
            ),
            (
                "CanExportTypeFromCurrentLocation",
                can_export_type_from_current_location,
            ),
            ("CanExportRoom", can_export_room),
            ("DeleteBlueprint", delete_blueprint),
            ("ExportBlueprint", export_blueprint),
            ("ExportRoomBlueprint", export_room_blueprint),
            ("GetBlueprintHyperlink", get_blueprint_hyperlink),
            ("GetBlueprintTypeForCode", get_blueprint_type_for_code),
            ("GetExportAvailability", get_export_availability),
            ("GetFeatureAvailability", get_feature_availability),
            ("GetImportAvailability", get_import_availability),
            ("ImportBlueprint", import_blueprint),
            ("IsShareCodeValid", is_share_code_valid),
            ("RenameBlueprint", rename_blueprint),
            ("RequestBlueprintCollection", request_blueprint_collection),
            ("RequestBlueprintContents", request_blueprint_contents),
            (
                "RequestBlueprintContentsForContext",
                request_blueprint_contents_for_context,
            ),
            ("StartImportRoomBlueprint", start_import_room_blueprint),
            (
                "UpdateBlueprintStringFromInput",
                update_blueprint_string_from_input,
            ),
        ],
    )
}
