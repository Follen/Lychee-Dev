// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_barber_shop.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::frame::event;
use crate::lua_api::methods::create_string;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
use std::collections::{BTreeMap, BTreeSet};

gameplay_view!(barber_shop_state, barber_shop_state_mut: BarberShopState => barber_shop);

#[derive(Clone, Debug, Default)]
pub struct BarberShopState {
    pub feature_flags: i32,
    pub current_character: Option<BarberShopCharacterData>,
    pub viewing_altered_form: bool,
    pub viewing_chr_model: Option<i32>,
    pub viewing_shapeshift_form: Option<i32>,
    pub available_customizations: Option<Vec<BarberShopCategory>>,
    pub choices: BTreeMap<i32, i32>,
    pub preview_choices: BTreeMap<i32, i32>,
    pub has_changes: bool,
    pub camera_zoom: f32,
    pub camera_distance_offset: f32,
    pub model_dressed: bool,
    pub seen_choices: BTreeSet<i32>,
    pub seen_options: BTreeSet<i32>,
}

#[derive(Clone, Debug, Default)]
pub struct BarberShopCategory {
    pub name: String,
    pub options: Vec<BarberShopOption>,
}

#[derive(Clone, Debug, Default)]
pub struct BarberShopCharacterData {
    pub name: String,
    pub file_name: String,
    pub alternate_form_race: Option<BarberShopAlternateFormRace>,
    pub create_screen_icon_atlas: String,
    pub sex: i32,
}

#[derive(Clone, Debug, Default)]
pub struct BarberShopAlternateFormRace {
    pub race_id: i32,
    pub name: String,
    pub file_name: String,
    pub create_screen_icon_atlas: String,
}

#[derive(Clone, Debug, Default)]
pub struct BarberShopOption {
    pub option_id: i32,
    pub name: String,
    pub current_choice_id: Option<i32>,
}

fn get_current_character_data(state: &mut LuaState) -> LuaResult<u32> {
    let data = some_or_return!(
        barber_shop_state(state)?.current_character.clone(),
        lua_values!(state, Val::Nil)
    );
    lua_values!(state, build_character_data_table(state, &data))
}

fn has_altered_form(state: &mut LuaState) -> LuaResult<u32> {
    lua_values!(
        state,
        barber_shop_state(state)?
            .current_character
            .as_ref()
            .is_some_and(|character| character.alternate_form_race.is_some())
    )
}

fn reset_customization_choices(state: &mut LuaState) -> LuaResult<u32> {
    {
        let mut barber_shop = barber_shop_state_mut(state)?;
        barber_shop.choices.clear();
        barber_shop.preview_choices.clear();
        barber_shop.has_changes = false;
    }
    event(state, "BARBER_SHOP_FORCE_CUSTOMIZATIONS_UPDATE", &[])?;
    Ok(0)
}

fn apply_customization_choices(state: &mut LuaState) -> LuaResult<u32> {
    {
        let mut barber_shop = barber_shop_state_mut(state)?;
        let preview = std::mem::take(&mut barber_shop.preview_choices);
        for (option_id, choice_id) in preview {
            barber_shop.choices.insert(option_id, choice_id);
        }
        barber_shop.has_changes = false;
    }
    event(state, "BARBER_SHOP_RESULT", &[Val::Bool(true)])?;
    event(state, "BARBER_SHOP_APPEARANCE_APPLIED", &[])?;
    lua_values!(state, true)
}

fn get_available_customizations(state: &mut LuaState) -> LuaResult<u32> {
    let categories = some_or_return!(
        barber_shop_state(state)?.available_customizations.clone(),
        lua_values!(state, Val::Nil)
    );
    lua_values!(
        state,
        lua_array!(state, category in categories.iter() => build_category_table(state, category)),
    )
}

fn set_customization_choice(state: &mut LuaState) -> LuaResult<u32> {
    lua_args!(state; option_id: i32, choice_id: i32);
    {
        let mut barber_shop = barber_shop_state_mut(state)?;
        barber_shop.choices.insert(option_id, choice_id);
        barber_shop.has_changes = true;
    }
    event(state, "BARBER_SHOP_COST_UPDATE", &[])?;
    Ok(0)
}

fn clear_preview_choices(state: &mut LuaState) -> LuaResult<u32> {
    let clear_saved = bool::from_stack(state, 1).unwrap_or(false);
    let mut barber_shop = barber_shop_state_mut(state)?;
    barber_shop.preview_choices.clear();
    if clear_saved {
        barber_shop.choices.clear();
        barber_shop.has_changes = false;
    }
    Ok(0)
}

fn preview_customization_choice(state: &mut LuaState) -> LuaResult<u32> {
    lua_args!(state; option_id: i32, choice_id: i32);
    let mut barber_shop = barber_shop_state_mut(state)?;
    barber_shop.preview_choices.insert(option_id, choice_id);
    Ok(0)
}

fn set_viewing_altered_form(state: &mut LuaState) -> LuaResult<u32> {
    let viewing = bool::from_stack(state, 1)?;
    barber_shop_state_mut(state)?.viewing_altered_form = viewing;
    event(state, "BARBER_SHOP_FORCE_CUSTOMIZATIONS_UPDATE", &[])?;
    Ok(0)
}

fn set_viewing_shapeshift_form(state: &mut LuaState) -> LuaResult<u32> {
    let form_id = optional_int_from_stack(state, 1);
    barber_shop_state_mut(state)?.viewing_shapeshift_form = form_id;
    event(state, "BARBER_SHOP_CAMERA_VALUES_UPDATED", &[])?;
    Ok(0)
}

fn set_viewing_chr_model(state: &mut LuaState) -> LuaResult<u32> {
    let chr_model_id = optional_int_from_stack(state, 1);
    barber_shop_state_mut(state)?.viewing_chr_model = chr_model_id;
    event(state, "BARBER_SHOP_CAMERA_VALUES_UPDATED", &[])?;
    Ok(0)
}

fn set_selected_sex(state: &mut LuaState) -> LuaResult<u32> {
    let sex_id = i32::from_stack(state, 1)?;
    {
        let mut barber_shop = barber_shop_state_mut(state)?;
        if let Some(character) = barber_shop.current_character.as_mut() {
            character.sex = sex_id;
        }
    }
    event(state, "BARBER_SHOP_CAMERA_VALUES_UPDATED", &[])?;
    Ok(0)
}

fn build_character_data_table(state: &mut LuaState, data: &BarberShopCharacterData) -> Val {
    let name_val = create_string(state, &data.name);
    let file_name_val = create_string(state, &data.file_name);
    let icon_atlas_val = create_string(state, &data.create_screen_icon_atlas);
    let alternate_form_val = match &data.alternate_form_race {
        Some(form) => build_alternate_form_table(state, form),
        None => Val::Nil,
    };
    lua_record!(state, {
        "name" => name_val,
        "fileName" => file_name_val,
        "alternateFormRaceData" => alternate_form_val,
        "createScreenIconAtlas" => icon_atlas_val,
        "sex" => data.sex,
    })
}

fn build_alternate_form_table(state: &mut LuaState, form: &BarberShopAlternateFormRace) -> Val {
    let name_val = create_string(state, &form.name);
    let file_name_val = create_string(state, &form.file_name);
    let icon_atlas_val = create_string(state, &form.create_screen_icon_atlas);
    lua_record!(state, {
        "raceID" => form.race_id,
        "name" => name_val,
        "fileName" => file_name_val,
        "createScreenIconAtlas" => icon_atlas_val,
    })
}

fn build_category_table(state: &mut LuaState, category: &BarberShopCategory) -> Val {
    let name_val = create_string(state, &category.name);
    let options_val = build_options_table(state, &category.options);
    lua_record!(state, { "name" => name_val, "options" => options_val })
}

fn build_options_table(state: &mut LuaState, options: &[BarberShopOption]) -> Val {
    lua_array!(state, option in options.iter() => build_option_table(state, option))
}

fn build_option_table(state: &mut LuaState, option: &BarberShopOption) -> Val {
    let name_val = create_string(state, &option.name);
    lua_record!(state, {
        "optionID" => option.option_id,
        "name" => name_val,
        "currentChoice" => optional_id_val(option.current_choice_id),
    })
}

fn optional_int_from_stack(state: &LuaState, slot: i32) -> Option<i32> {
    i32::from_stack(state, slot).ok()
}

fn optional_id_val(value: Option<i32>) -> Val {
    match value {
        Some(n) => Val::Num(n as f64),
        None => Val::Nil,
    }
}
c_ns_fns! { install, "C_BarberShop";
    "HasCustomizationFeature" => lua_call!(|state, mask: i32| {
        let flags = barber_shop_state(state)?.feature_flags;
        lua_values!(state, (flags & mask) != 0)
    }),
    "GetCurrentCharacterData" => get_current_character_data,
    "IsViewingAlteredForm" => sim_get!(gameplay.barber_shop.viewing_altered_form),
    "HasAlteredForm" => has_altered_form,
    "GetViewingChrModel" => sim_get!(|h| optional_id_val(h.gameplay.barber_shop.viewing_chr_model)),
    "Cancel" => lua_action!(|state| event(state, "BARBER_SHOP_RESULT", &[Val::Bool(false)])?),
    "ResetCustomizationChoices" => reset_customization_choices,
    "ApplyCustomizationChoices" => apply_customization_choices,
    "HasAnyChanges" => sim_get!(gameplay.barber_shop.has_changes),
    "GetAvailableCustomizations" => get_available_customizations,
    "SetCustomizationChoice" => set_customization_choice,
    "ClearPreviewChoices" => clear_preview_choices,
    "PreviewCustomizationChoice" => preview_customization_choice,
    "MarkCustomizationChoiceAsSeen" => sim_set!(|h, choice_id: i32| {
        h.gameplay.barber_shop.seen_choices.insert(choice_id)
    }),
    "MarkCustomizationOptionAsSeen" => sim_set!(|h, option_id: i32| {
        h.gameplay.barber_shop.seen_options.insert(option_id)
    }),
    "SaveSeenChoices" => sim_noop!(),
    "GetCurrentCameraZoom" => sim_get!(gameplay.barber_shop.camera_zoom as f64),
    "SetCameraZoomLevel" => sim_set!(f32 => gameplay.barber_shop.camera_zoom),
    "ZoomCamera" => sim_set!(|h, delta: f32| h.gameplay.barber_shop.camera_zoom += delta),
    "RotateCamera" => lua_action!(|state| event(state, "BARBER_SHOP_CAMERA_VALUES_UPDATED", &[])?),
    "ResetCameraRotation" => lua_action!(|state| event(state, "BARBER_SHOP_CAMERA_VALUES_UPDATED", &[])?),
    "SetViewingAlteredForm" => set_viewing_altered_form,
    "SetViewingShapeshiftForm" => set_viewing_shapeshift_form,
    "SetViewingChrModel" => set_viewing_chr_model,
    "SetModelDressState" => sim_set!(bool => gameplay.barber_shop.model_dressed),
    "SetCameraDistanceOffset" => sim_set!(f32 => gameplay.barber_shop.camera_distance_offset),
    "RandomizeCustomizationChoices" => lua_action!(|state| {
        event(state, "BARBER_SHOP_FORCE_CUSTOMIZATIONS_UPDATE", &[])?
    }),
    "SetSelectedSex" => set_selected_sex,
}
