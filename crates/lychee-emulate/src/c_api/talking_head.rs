// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_talking_head.rs, GPL-3.0-only).
use crate::bridge::stack_val;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Debug, Default)]
pub struct TalkingHeadState {
    pub current_line: Option<TalkingHeadLine>,
    pub conversations_deferred: bool,
    pub ignored: bool,
}

#[derive(Clone, Debug, Default)]
pub struct TalkingHeadLine {
    pub display_info: f64,
    pub camera_id: f64,
    pub voiceover: Option<f64>,
    pub duration: f64,
    pub line_number: f64,
    pub number_of_lines: f64,
    pub name: String,
    pub text: String,
    pub is_new: bool,
    pub texture_kit: Option<String>,
    pub animation: TalkingHeadAnimationInfo,
}

#[derive(Clone, Debug, Default)]
pub struct TalkingHeadAnimationInfo {
    pub animation_kit: Option<f64>,
    pub intro_animation: Option<f64>,
    pub loop_animation: Option<f64>,
    pub line_duration: Option<f64>,
}

fn get_conversations_deferred(state: &mut LuaState) -> LuaResult<u32> {
    let deferred = sim(state)?.gameplay.talking_head.conversations_deferred;
    state.push(Val::Bool(deferred));
    Ok(1)
}

fn set_conversations_deferred(state: &mut LuaState) -> LuaResult<u32> {
    let deferred = !matches!(stack_val(state, 1), Val::Nil | Val::Bool(false));
    sim_mut(state)?.gameplay.talking_head.conversations_deferred = deferred;
    Ok(0)
}

fn ignore_current_talking_head(state: &mut LuaState) -> LuaResult<u32> {
    sim_mut(state)?.gameplay.talking_head.ignored = true;
    Ok(0)
}

fn is_current_talking_head_ignored(state: &mut LuaState) -> LuaResult<u32> {
    let ignored = sim(state)?.gameplay.talking_head.ignored;
    state.push(Val::Bool(ignored));
    Ok(1)
}

fn get_current_line_info(state: &mut LuaState) -> LuaResult<u32> {
    let Some(line) = sim(state)?.gameplay.talking_head.current_line.clone() else {
        return Ok(0);
    };
    push_line_info(state, &line);
    Ok(10)
}

fn push_line_info(state: &mut LuaState, line: &TalkingHeadLine) {
    push_number(state, line.display_info);
    push_number(state, line.camera_id);
    push_optional_number(state, line.voiceover);
    push_number(state, line.duration);
    push_number(state, line.line_number);
    push_number(state, line.number_of_lines);
    push_string(state, &line.name);
    push_string(state, &line.text);
    state.push(Val::Bool(line.is_new));
    push_optional_string(state, line.texture_kit.as_deref());
}

fn get_current_line_animation_info(state: &mut LuaState) -> LuaResult<u32> {
    let Some(line) = sim(state)?.gameplay.talking_head.current_line.clone() else {
        return Ok(0);
    };
    push_optional_number(state, line.animation.animation_kit);
    push_optional_number(state, line.animation.intro_animation);
    push_optional_number(state, line.animation.loop_animation);
    push_optional_number(state, line.animation.line_duration);
    Ok(4)
}

fn push_number(state: &mut LuaState, value: f64) {
    state.push(Val::Num(value));
}

fn push_optional_number(state: &mut LuaState, value: Option<f64>) {
    state.push(value.map_or(Val::Nil, Val::Num));
}

fn push_string(state: &mut LuaState, value: &str) {
    let string = state.gc.intern_string(value.as_bytes());
    state.push(Val::Str(string));
}

fn push_optional_string(state: &mut LuaState, value: Option<&str>) {
    let value = match value {
        Some(text) => Val::Str(state.gc.intern_string(text.as_bytes())),
        None => Val::Nil,
    };
    state.push(value);
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_TalkingHead",
        &[
            ("GetConversationsDeferred", get_conversations_deferred),
            (
                "GetCurrentLineAnimationInfo",
                get_current_line_animation_info,
            ),
            ("GetCurrentLineInfo", get_current_line_info),
            ("IgnoreCurrentTalkingHead", ignore_current_talking_head),
            (
                "IsCurrentTalkingHeadIgnored",
                is_current_talking_head_ignored,
            ),
            ("SetConversationsDeferred", set_conversations_deferred),
        ],
    )
}
