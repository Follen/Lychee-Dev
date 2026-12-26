// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/mod.rs, GPL-3.0-only).
use crate::DataLookup;
use crate::bridge::{IntoStack, stack_val};
use crate::c_api::source_family;
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::methods::val_to_string;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val, runtime_error};
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    c_ns!(state, "C_AuthChallenge", {
        "SetFrame" => |s| {
            if !lychee_lua_vm::api::state_is_secure(s) {
                return Ok(0);
            }
            let id = crate::lua_api::frame::id(s, stack_val(s, 1))?;
            if sim(s)?.widgets.get(id).is_some_and(|f| f.full_lockdown) {
                sim_mut(s)?.gameplay.auth_challenge_frame = Some(id);
            }
            Ok(0)
        },
    })?;
    c_ns!(state, "C_ModelInfo", {
        "GetModelSceneInfoByID" => model_scene_info,
        "GetModelSceneActorInfoByID" => model_scene_actor_info,
        "GetModelSceneCameraInfoByID" => model_scene_camera_info,
        "GetModelSceneActorDisplayInfoByID" => |s| {
            crate::lua_api::methods::create_table(s).into_stack(s)
        },
        "AddActiveModelScene" => |_| Ok(0),
        "AddActiveModelSceneActor" => |_| Ok(0),
        "ClearActiveModelScene" => |_| Ok(0),
        "ClearActiveModelSceneActor" => |_| Ok(0),
    })?;
    c_ns!(state, "C_SettingsUtil", { "OpenSettingsPanel" => open_settings })?;
    if source_family(state)?.is_mainline_family() {
        c_ns!(state, "C_Widget", { "IsWidget" => is_widget })?;
        c_ns!(state, "C_SettingsUtil", {
            "NotifySettingsLoaded" => lua_action!(|state| {
                crate::lua_api::frame::event(state, "SETTINGS_LOADED", &[])?
            }),
        })?;
        c_ns!(state, "C_FrameManager", { "GetFrameVisibilityState" => managed_frame_visibility })?;
        c_ns!(state, "C_EditMode", {
            "GetEditModeDefaultLayout" => |s| 0.into_stack(s),
            "GetLayouts" => |s| {
                let layouts = crate::lua_api::methods::create_table(s);
                let out = lua_obj!(s, { "activeLayout" => 1 });
                crate::lua_api::methods::table_set(s, out, "layouts", layouts);
                out.into_stack(s)
            },
            "SaveLayouts" => |_| Ok(0),
            "SetActiveLayout" => |_| Ok(0),
            "ConvertStringToLayoutInfo" => |_| Ok(0),
        })?;
    }
    c_ns!(state, "C_ScriptedAnimations", {
        "GetAllScriptedAnimationEffects" => get_all_scripted_animation_effects,
    })?;
    c_ns!(state, "C_Texture", {
        "GetAtlasInfo" => get_atlas_info,
        "GetAtlasExists" => get_atlas_exists,
        "GetAtlasID" => get_atlas_id,
        "GetAtlasElementID" => get_atlas_element_id,
        "GetAtlasElements" => get_atlas_elements,
        "GetFilenameFromFileDataID" => get_filename_from_file_data_id,
        "ClearTitleIconTexture" => clear_title_icon_texture,
        "GetTitleIconTexture" => get_title_icon_texture,
        "IsTitleIconTextureReady" => is_title_icon_texture_ready,
        "SetTitleIconTexture" => set_title_icon_texture,
        "SetURLTexture" => set_url_texture,
    })?;
    if matches!(
        sim(state)?.profile.channel,
        lychee_core::ChannelId::Retail
            | lychee_core::ChannelId::Ptr
            | lychee_core::ChannelId::Ptr2
            | lychee_core::ChannelId::Forever
            | lychee_core::ChannelId::ForeverPtr
    ) {
        c_ns!(state, "C_Texture", {
            "GetBestTitleIconVersion" => |s| {
                let desired = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
                desired.min(2).into_stack(s)
            },
        })?;
    }
    c_ns!(state, "C_XMLUtil", { "GetTemplateInfo" => get_template_info })?;
    c_ns!(state, "C_Widget", {
        "IsFrameWidget" => lua_get!(|state| crate::lua_api::frame::id(state, crate::bridge::stack_val(state, 1))
        .is_ok_and(|id| sim(state).is_ok_and(|s| s.widgets.get(id).is_some()))),
    })?;
    c_ns!(state, "C_EventUtils", { "IsEventValid" => is_valid_event })?;
    c_ns!(state, "C_UI", {
        "GetUIParent" => get_ui_parent,
        "GetWorldFrame" => get_world_frame,
        "Reload" => sim_set!(|h| h.ui_reload_requested = true),
    })?;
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
    crate::lua_api::methods::create_table(state).into_stack(state)
}

fn builtin_spinner_atlas_dims(key: &str) -> Option<(u32, u32)> {
    match key.to_ascii_lowercase().as_str() {
        "spinner_ring" | "spinner_sparks" => Some((142_u32, 142_u32)),
        "spinner_shadow" => Some((201_u32, 201_u32)),
        "plunderstorm-glues-queue-pending-spinner-back"
        | "plunderstorm-glues-queue-pending-spinner-front-solo"
        | "plunderstorm-glues-queue-pending-spinner-front-duo"
        | "plunderstorm-glues-queue-pending-spinner-front-trio" => Some((86_u32, 86_u32)),
        _ => None,
    }
}

fn get_atlas_info(state: &mut LuaState) -> LuaResult<u32> {
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let s = sim(state)?;
    let data = &*s.data_provider;
    let info = data.atlas_by_name(&key);
    drop(s);
    match info {
        DataLookup::Found { value: a, .. } => {
            let v = json_to_lua_value(
                state,
                serde_json::json!({"width":a.width,"height":a.height,"file":a.file_data_id,"leftTexCoord":a.left_tex_coord,"rightTexCoord":a.right_tex_coord,"topTexCoord":a.top_tex_coord,"bottomTexCoord":a.bottom_tex_coord,"tilesHorizontally":a.tiles_horizontally,"tilesVertically":a.tiles_vertically}),
            );
            state.push(v);
            Ok(1)
        }
        DataLookup::Unavailable { .. } => {
            // Built-in Blizzard_SharedXML SpinnerTemplate atlases when running without a local CASC root.
            if let Some((w, h)) = builtin_spinner_atlas_dims(&key) {
                let v = json_to_lua_value(
                    state,
                    serde_json::json!({"width":w,"height":h,"file":0,"leftTexCoord":0.0,"rightTexCoord":1.0,"topTexCoord":0.0,"bottomTexCoord":1.0,"tilesHorizontally":false,"tilesVertically":false}),
                );
                state.push(v);
                return Ok(1);
            }
            Ok(0)
        }
        DataLookup::NotFound | DataLookup::EncryptedRow { .. } => Ok(0),
    }
}

fn get_atlas_exists(state: &mut LuaState) -> LuaResult<u32> {
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let s = sim(state)?;
    let data = &*s.data_provider;
    let exists = match data.atlas_by_name(&key) {
        DataLookup::Found { .. } => true,
        DataLookup::Unavailable { .. } => builtin_spinner_atlas_dims(&key).is_some(),
        _ => false,
    };
    drop(s);
    Val::Bool(exists).into_stack(state)
}

fn get_atlas_id(state: &mut LuaState) -> LuaResult<u32> {
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let s = sim(state)?;
    let id = match s.data_provider.atlas_by_name(&key) {
        DataLookup::Found { value: a, .. } => a.file_data_id,
        _ => 0,
    };
    drop(s);
    id.into_stack(state)
}

fn get_atlas_element_id(state: &mut LuaState) -> LuaResult<u32> {
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let s = sim(state)?;
    let found = matches!(
        s.data_provider.atlas_by_name(&key),
        DataLookup::Found { .. }
    );
    drop(s);
    let id = if found {
        // Stable deterministic non-zero element ID derived from atlas name when found.
        let mut h = 2166136261_u32;
        for b in key.as_bytes() {
            h ^= u32::from(b.to_ascii_lowercase());
            h = h.wrapping_mul(16777619);
        }
        h.max(1)
    } else {
        0
    };
    id.into_stack(state)
}

fn get_atlas_elements(state: &mut LuaState) -> LuaResult<u32> {
    crate::lua_api::methods::create_table(state).into_stack(state)
}

fn get_filename_from_file_data_id(state: &mut LuaState) -> LuaResult<u32> {
    let file_id = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    let exists = file_id > 0 && sim(state)?.data_provider.has_asset_file_id(file_id);
    if exists {
        format!("FileDataID/{file_id}").into_stack(state)
    } else {
        "".into_stack(state)
    }
}

fn clear_title_icon_texture(state: &mut LuaState) -> LuaResult<u32> {
    if let Ok(id) = crate::lua_api::frame::id(state, stack_val(state, 1))
        && let Some(f) = sim_mut(state)?.widgets.get_mut_visual(id)
    {
        f.texture = None;
        f.texture_file_data_id = None;
    }
    Ok(0)
}

fn set_title_icon_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = crate::lua_api::frame::id(state, stack_val(state, 1))?;
    let title_id = val_to_string(state, stack_val(state, 2)).unwrap_or_default();
    let version = Option::<u32>::from_stack(state, 3)?.unwrap_or(0);
    if let Some(f) = sim_mut(state)?.widgets.get_mut_visual(id) {
        f.texture = Some(format!("titleicon:{title_id}:{version}"));
    }
    Ok(0)
}

fn is_title_icon_texture_ready(state: &mut LuaState) -> LuaResult<u32> {
    let title_id = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    (!title_id.is_empty()).into_stack(state)
}

fn get_title_icon_texture(state: &mut LuaState) -> LuaResult<u32> {
    let title_id = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let cb = stack_val(state, 3);
    if matches!(cb, Val::Function(_)) {
        let ok = !title_id.is_empty();
        let tex = crate::lua_api::methods::create_string(state, &format!("titleicon:{title_id}"));
        crate::lua_api::methods::call_function_state(state, cb, &[Val::Bool(ok), tex])?;
    }
    Ok(0)
}

fn set_url_texture(state: &mut LuaState) -> LuaResult<u32> {
    if sim(state)?.world.in_combat {
        return Ok(0);
    }
    let id = crate::lua_api::frame::id(state, stack_val(state, 1))?;
    let url = val_to_string(state, stack_val(state, 2)).unwrap_or_default();
    if let Some(f) = sim_mut(state)?.widgets.get_mut_visual(id) {
        f.texture = if url.is_empty() { None } else { Some(url) };
    }
    Ok(0)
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

use crate::bridge::FromStack;
fn is_valid_event(state: &mut LuaState) -> LuaResult<u32> {
    let event = String::from_stack(state, 1)?;
    let valid = {
        let s = sim(state)?;
        crate::event::is_valid_event(&event, &s.profile) || s.catalog.events.contains(&event)
    };
    valid.into_stack(state)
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

fn model_scene_actor_info(state: &mut LuaState) -> LuaResult<u32> {
    let actor_id = <i64 as crate::bridge::FromStack>::from_stack(state, 1)?;
    if actor_id <= 0 {
        state.push(Val::Nil);
        return Ok(1);
    }
    let tag = crate::lua_api::methods::create_string(state, &format!("actor_{actor_id}"));
    let pos = crate::lua_api::methods::create_table(state);
    if let Val::Table(t) = pos {
        for (i, v) in [0.0, 0.0, 0.0].into_iter().enumerate() {
            crate::lua_api::methods::table_set_num(state, t, (i + 1) as f64, Val::Num(v));
        }
    }
    let info = lua_record!(state, {
        "modelActorID" => Val::Num(actor_id as f64),
        "scriptTag" => tag,
        "position" => pos,
        "yaw" => Val::Num(0.0),
        "pitch" => Val::Num(0.0),
        "roll" => Val::Num(0.0),
        "normalizeScaleAggressively" => Val::Bool(false),
        "useCenterForOriginX" => Val::Bool(false),
        "useCenterForOriginY" => Val::Bool(false),
        "useCenterForOriginZ" => Val::Bool(false),
        "modelActorDisplayID" => Val::Num(0.0),
    });
    state.push(info);
    Ok(1)
}

fn model_scene_camera_info(state: &mut LuaState) -> LuaResult<u32> {
    let camera_id = <i64 as crate::bridge::FromStack>::from_stack(state, 1)?;
    if camera_id <= 0 {
        state.push(Val::Nil);
        return Ok(1);
    }
    let tag = crate::lua_api::methods::create_string(state, &format!("camera_{camera_id}"));
    let info = lua_record!(state, {
        "modelSceneCameraID" => Val::Num(camera_id as f64),
        "scriptTag" => tag,
        "cameraType" => Val::Num(0.0),
        "target" => Val::Num(0.0),
        "yaw" => Val::Num(0.0),
        "pitch" => Val::Num(0.0),
        "roll" => Val::Num(0.0),
        "zoomDistance" => Val::Num(5.0),
        "minZoomDistance" => Val::Num(1.0),
        "maxZoomDistance" => Val::Num(10.0),
        "zoomedTargetOffset" => Val::Num(0.0),
        "zoomedYawOffset" => Val::Num(0.0),
        "zoomedPitchOffset" => Val::Num(0.0),
        "zoomedRollOffset" => Val::Num(0.0),
        "flags" => Val::Num(0.0),
        "readableTag" => tag,
    });
    state.push(info);
    Ok(1)
}
