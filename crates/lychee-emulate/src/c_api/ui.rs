// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/mod.rs, GPL-3.0-only).
use crate::DataLookup;
use crate::bridge::{IntoStack, stack_val};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::methods::val_to_string;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val, runtime_error};
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_AuthChallenge",
        &[("SetFrame", |s| {
            if !lychee_lua_vm::api::state_is_secure(s) {
                return Ok(0);
            }
            let id = crate::lua_api::frame::id(s, stack_val(s, 1))?;
            if sim(s)?.widgets.get(id).is_some_and(|f| f.full_lockdown) {
                sim_mut(s)?.gameplay.auth_challenge_frame = Some(id);
            }
            Ok(0)
        })],
    )?;
    super::register_namespace(
        state,
        "C_ModelInfo",
        &[("GetModelSceneInfoByID", model_scene_info)],
    )?;
    super::register_namespace(
        state,
        "C_SettingsUtil",
        &[("OpenSettingsPanel", open_settings)],
    )?;
    if sim(state)?.profile.source_family.is_mainline_family() {
        super::register_namespace(state, "C_Widget", &[("IsWidget", is_widget)])?;
        super::register_namespace(
            state,
            "C_SettingsUtil",
            &[("NotifySettingsLoaded", notify_settings)],
        )?;
        super::register_namespace(
            state,
            "C_FrameManager",
            &[("GetFrameVisibilityState", managed_frame_visibility)],
        )?;
        super::register_namespace(
            state,
            "C_EditMode",
            &[("GetEditModeDefaultLayout", |s| 0.into_stack(s))],
        )?;
    }
    super::register_namespace(
        state,
        "C_ScriptedAnimations",
        &[(
            "GetAllScriptedAnimationEffects",
            get_all_scripted_animation_effects,
        )],
    )?;
    super::register_namespace(
        state,
        "C_Texture",
        &[
            ("GetAtlasInfo", get_atlas_info),
            ("GetAtlasExists", get_atlas_exists),
        ],
    )?;
    super::register_namespace(
        state,
        "C_XMLUtil",
        &[("GetTemplateInfo", get_template_info)],
    )?;
    super::register_namespace(state, "C_Widget", &[("IsFrameWidget", is_frame_widget)])?;
    super::register_namespace(state, "C_EventUtils", &[("IsEventValid", is_valid_event)])?;
    super::register_namespace(
        state,
        "C_UI",
        &[
            ("GetUIParent", get_ui_parent),
            ("GetWorldFrame", get_world_frame),
            ("Reload", reload),
        ],
    )?;
    Ok(())
}
fn get_all_scripted_animation_effects(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let data = &*s.data_provider;
    let effects = data.scripted_animation_effects();
    drop(s);
    if let DataLookup::Found { value, .. } = effects {
        return json_to_lua_value(state, value).into_stack(state);
    }
    Err(runtime_error("UIScriptedAnimationEffect data unavailable"))
}

fn get_atlas_info(state: &mut LuaState) -> LuaResult<u32> {
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let s = sim(state)?;
    let data = &*s.data_provider;
    let info = data.atlas_by_name(&key);
    drop(s);
    if let DataLookup::Found { value: a, .. } = info {
        let v = json_to_lua_value(
            state,
            serde_json::json!({"width":a.width,"height":a.height,"file":a.file_data_id,"leftTexCoord":a.left_tex_coord,"rightTexCoord":a.right_tex_coord,"topTexCoord":a.top_tex_coord,"bottomTexCoord":a.bottom_tex_coord,"tilesHorizontally":a.tiles_horizontally,"tilesVertically":a.tiles_vertically}),
        );
        state.push(v);
        return Ok(1);
    }
    Ok(0)
}

fn get_atlas_exists(state: &mut LuaState) -> LuaResult<u32> {
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let s = sim(state)?;
    let data = &*s.data_provider;
    let result = Val::Bool(matches!(data.atlas_by_name(&key), DataLookup::Found { .. }));
    drop(s);
    result.into_stack(state)
}

fn get_template_info(state: &mut LuaState) -> LuaResult<u32> {
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let info = sim_mut(state)?.templates.get_template_info(&key);
    if let Some(i) = info {
        let v = json_to_lua_value(
            state,
            serde_json::json!({"type":i.frame_type,"frameType":i.frame_type,"frameTemplate":i.template_name,"template":i.template_name,"width":i.width,"height":i.height,"keyValues":i.key_values.iter().map(|kv|{let mut v=serde_json::json!({"key":kv.key,"value":kv.value});if let Some(ty)=&kv.value_type{v["type"]=ty.clone().into();}v}).collect::<Vec<_>>() }),
        );
        return v.into_stack(state);
    }
    Ok(0)
}

fn get_ui_parent(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let name = "UIParent";
    let id = s.widgets.get_id_by_name(name);
    drop(s);
    let v = id.map_or(Val::Nil, |id| crate::lua_api::frame::reference(state, id));
    v.into_stack(state)
}

fn get_world_frame(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let name = "WorldFrame";
    let id = s.widgets.get_id_by_name(name);
    drop(s);
    let v = id.map_or(Val::Nil, |id| crate::lua_api::frame::reference(state, id));
    v.into_stack(state)
}

fn reload(state: &mut LuaState) -> LuaResult<u32> {
    sim_mut(state)?.ui_reload_requested = true;
    Ok(0)
}

use crate::bridge::FromStack;
fn is_valid_event(state: &mut LuaState) -> LuaResult<u32> {
    let event = String::from_stack(state, 1)?;
    let valid = {
        let s = sim(state)?;
        crate::event::is_valid_event(&event, &s.profile) || s.catalog.events.contains(&event)
    };
    valid.into_stack(state)
}

fn is_frame_widget(state: &mut LuaState) -> LuaResult<u32> {
    let known = crate::lua_api::frame::id(state, crate::bridge::stack_val(state, 1))
        .is_ok_and(|id| sim(state).is_ok_and(|s| s.widgets.get(id).is_some()));
    known.into_stack(state)
}
pub(crate) fn enumerate_frames(state: &mut LuaState) -> LuaResult<u32> {
    let current = crate::bridge::stack_val(state, 1);
    let id = if current.is_nil() {
        0
    } else {
        crate::lua_api::frame::id(state, current)?
    };
    let next = sim(state)?.widgets.next_enumerable_id_after(id);
    let value = next.map_or(lychee_lua_vm::Val::Nil, |n| {
        crate::lua_api::frame::reference(state, n)
    });
    value.into_stack(state)
}

use lychee_lua_vm::LuaApiMut;
fn is_widget(state: &mut LuaState) -> LuaResult<u32> {
    let id = crate::lua_api::frame::id(state, stack_val(state, 1)).ok();
    let s = sim(state)?;
    let recognized = id.is_some_and(|id| {
        s.widgets
            .get(id)
            .is_some_and(|f| f.object_type_name.as_deref() != Some("ControlPoint"))
            && !s.anim_frame_to_group.contains_key(&id)
            && !s.anim_frame_to_anim.contains_key(&id)
    });
    drop(s);
    recognized.into_stack(state)
}
fn managed_frame_visibility(state: &mut LuaState) -> LuaResult<u32> {
    let t = u32::from_stack(state, 1)?;
    let shown = sim(state)?
        .gameplay
        .managed_frame_visibility
        .get(t as usize)
        .copied()
        .ok_or_else(|| runtime_error("expected UIFrameType"))?;
    shown.into_stack(state)
}
fn notify_settings(state: &mut LuaState) -> LuaResult<u32> {
    crate::lua_api::frame::event(state, "SETTINGS_LOADED", &[])?;
    Ok(0)
}
fn open_settings(state: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<f64>::from_stack(state, 1)?.unwrap_or_default();
    let panel = state.get_global_val("SettingsPanel");
    let mixin = state.get_global_val("SettingsPanelMixin");
    let open = crate::lua_api::methods::table_get_static(state, mixin, "OpenToCategory");
    if !panel.is_nil() && matches!(open, Val::Function(_)) {
        crate::lua_api::methods::call_function_state(
            state,
            open,
            &[panel, Val::Num(id), stack_val(state, 2)],
        )?;
    }
    Ok(0)
}

fn model_scene_info(state: &mut LuaState) -> LuaResult<u32> {
    let id = <u32 as crate::bridge::FromStack>::from_stack(state, 1)?;
    let lookup = crate::lua_api::sim(state)?.data_provider.model_scene(id);
    let crate::DataLookup::Found { value: scene, .. } = lookup else {
        state.push(Val::Nil);
        return Ok(1);
    };
    state.push(Val::Num(f64::from(scene.scene_type)));
    for ids in [scene.cameras, scene.actors] {
        let table = crate::lua_api::methods::create_table(state);
        state.push(table);
        if let Val::Table(t) = table {
            for (i, id) in ids.into_iter().enumerate() {
                crate::lua_api::methods::table_set_num(
                    state,
                    t,
                    (i + 1) as f64,
                    Val::Num(f64::from(id)),
                );
            }
        }
    }
    state.push(Val::Num(0.0));
    Ok(4)
}
