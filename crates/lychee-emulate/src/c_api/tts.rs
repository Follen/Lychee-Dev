// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_tts_settings.rs and c_api/c_tts_settings.lua, GPL-3.0-only).
use crate::{
    SimState,
    bridge::{FromStack, IntoStack, stack_val},
    lua_api::methods::*,
};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub enum Voice {
    Id(i32),
    Name(String),
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Channel {
    name: String,
    shortcut: String,
    local_id: i32,
    instance_id: i32,
    zone_channel_id: i32,
    channel_type: i32,
}
#[derive(Debug, Clone)]
pub struct Preferences {
    rate: f64,
    volume: f64,
    voices: [Voice; 2],
    settings: [bool; 5],
    chat: BTreeSet<String>,
    channels: BTreeSet<Channel>,
    keys: BTreeSet<String>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            rate: 0.,
            volume: 100.,
            voices: [Voice::Id(0), Voice::Id(1)],
            settings: [true, true, true, true, false],
            chat: [
                "EMOTE",
                "SYSTEM",
                "WHISPER",
                "SAY",
                "YELL",
                "PARTY_LEADER",
                "PARTY",
                "OFFICER",
                "GUILD",
                "GUILD_ACHIEVEMENT",
                "ACHIEVEMENT",
                "RAID_LEADER",
                "RAID",
                "RAID_WARNING",
                "INSTANCE_CHAT_LEADER",
                "INSTANCE_CHAT",
                "BN_WHISPER",
                "PING",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            channels: Default::default(),
            keys: Default::default(),
        }
    }
}
#[derive(Debug, Default, Clone)]
pub struct TextToSpeech {
    preferences: [Preferences; 2],
    character_saved: bool,
    pub proficiency: BTreeMap<i32, (u32, Option<u32>)>,
}
fn selected(s: &SimState) -> usize {
    usize::from(
        s.cvars
            .get(
                &s.world,
                s.data_provider.as_ref(),
                "TTSUseCharacterSettings",
            )
            .is_some_and(|v| crate::cvars::CVarStorage::bool_value(&v)),
    )
}
fn read<T>(s: &LuaState, f: impl FnOnce(&Preferences) -> T) -> LuaResult<T> {
    let host = borrow_state(s)?;
    Ok(f(&host.gameplay.tts.preferences[selected(&host)]))
}
fn edit(s: &LuaState, f: impl FnOnce(&mut Preferences)) -> LuaResult<u32> {
    let mut host = borrow_state_mut(s)?;
    let index = selected(&host);
    f(&mut host.gameplay.tts.preferences[index]);
    Ok(0)
}
fn number(s: &LuaState, index: i32, min: f64, max: f64) -> LuaResult<f64> {
    match stack_val(s, index) {
        Val::Num(n) if (min..=max).contains(&n) => Ok(n),
        _ => Err(runtime_error(
            "C_TTSSettings: value outside supported range",
        )),
    }
}
fn value(s: &LuaState, index: i32) -> LuaResult<bool> {
    match stack_val(s, index) {
        Val::Nil => Ok(false),
        Val::Bool(b) => Ok(b),
        _ => Err(runtime_error("C_TTSSettings requires a boolean")),
    }
}
fn index(s: &LuaState, max: usize) -> LuaResult<usize> {
    let n = number(s, 1, 0., max as f64)?;
    if n.fract() != 0. {
        return Err(runtime_error("invalid TTS option"));
    }
    Ok(n as usize)
}
fn channel(s: &mut LuaState) -> LuaResult<Channel> {
    let info = stack_val(s, 1);
    if !matches!(info, Val::Table(_)) {
        return Err(runtime_error("C_TTSSettings requires ChatChannelInfo"));
    }
    let mut string = |key| match table_get_static(s, info, key) {
        v @ Val::Str(_) => {
            val_to_string(s, v).ok_or_else(|| runtime_error("invalid ChatChannelInfo text"))
        }
        _ => Err(runtime_error("invalid ChatChannelInfo text")),
    };
    let name = string("name")?;
    let shortcut = string("shortcut")?;
    let mut integer = |key| match table_get_static(s, info, key) {
        Val::Num(n) if n.fract() == 0. && n >= f64::from(i32::MIN) && n <= f64::from(i32::MAX) => {
            Ok(n as i32)
        }
        _ => Err(runtime_error("invalid ChatChannelInfo integer")),
    };
    Ok(Channel {
        name,
        shortcut,
        local_id: integer("localID")?,
        instance_id: integer("instanceID")?,
        zone_channel_id: integer("zoneChannelID")?,
        channel_type: integer("channelType")?,
    })
}
fn set<T: Ord>(set: &mut BTreeSet<T>, key: T, enabled: bool) {
    if enabled {
        set.insert(key);
    } else {
        set.remove(&key);
    }
}
fn voice(s: &mut LuaState, want_name: bool) -> LuaResult<u32> {
    let key = index(s, 1)?;
    let selected = read(s, |p| p.voices[key].clone())?;
    match selected {
        Voice::Id(id) if !want_name => id.into_stack(s),
        Voice::Name(name) if want_name => name.into_stack(s),
        other => {
            let host = borrow_state(s)?;
            let record = host
                .gameplay
                .voice
                .local_tts_voices
                .iter()
                .find(|(id, name)| match &other {
                    Voice::Id(v) => v == id,
                    Voice::Name(v) => v == name,
                })
                .cloned()
                .ok_or_else(|| {
                    runtime_error("selected TTS voice has no supplied catalogue match")
                })?;
            drop(host);
            if want_name {
                record.1.into_stack(s)
            } else {
                record.0.into_stack(s)
            }
        }
    }
}
fn embedded_language(message: &str) -> Option<i32> {
    message.match_indices("|L").find_map(|(start, marker)| {
        let tail = &message[start + marker.len()..];
        let (body, _) = tail.split_once("|l")?;
        let (id, _) = body.split_once('-')?;
        id.parse().ok()
    })
}
fn should_override(s: &mut LuaState) -> LuaResult<u32> {
    let lang = i32::from_stack(s, 1)?;
    let message = String::from_stack(s, 2)?;
    let lang = if lang == 297 {
        embedded_language(&message).unwrap_or_default()
    } else {
        lang
    };
    let host = borrow_state(s)?;
    let result = lang != 0
        && (!host.world.units.contains_key("player")
            || host
                .gameplay
                .tts
                .proficiency
                .get(&lang)
                .is_some_and(|(required, current)| current.unwrap_or_default() < *required));
    drop(host);
    result.into_stack(s)
}

pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_TTSSettings",
        &[
            ("GetSpeechRate", |s| read(s, |p| p.rate)?.into_stack(s)),
            ("SetSpeechRate", |s| {
                let v = number(s, 1, -10., 10.)?;
                edit(s, |p| p.rate = v)
            }),
            ("GetSpeechVolume", |s| read(s, |p| p.volume)?.into_stack(s)),
            ("SetSpeechVolume", |s| {
                let v = number(s, 1, 0., 100.)?;
                edit(s, |p| p.volume = v)
            }),
            ("GetVoiceOptionID", |s| voice(s, false)),
            ("GetVoiceOptionName", |s| voice(s, true)),
            ("SetVoiceOption", |s| {
                let i = index(s, 1)?;
                let v = i32::from_stack(s, 2)?;
                edit(s, |p| p.voices[i] = Voice::Id(v))
            }),
            ("SetVoiceOptionName", |s| {
                let i = index(s, 1)?;
                let v = String::from_stack(s, 2)?;
                edit(s, |p| p.voices[i] = Voice::Name(v))
            }),
            ("GetSetting", |s| {
                let i = index(s, 4)?;
                read(s, |p| p.settings[i])?.into_stack(s)
            }),
            ("SetSetting", |s| {
                let i = index(s, 4)?;
                let v = value(s, 2)?;
                edit(s, |p| p.settings[i] = v)
            }),
            ("GetChatTypeEnabled", |s| {
                let name = String::from_stack(s, 1)?;
                read(s, |p| p.chat.contains(&name))?.into_stack(s)
            }),
            ("SetChatTypeEnabled", |s| {
                let name = String::from_stack(s, 1)?;
                let v = value(s, 2)?;
                edit(s, |p| set(&mut p.chat, name, v))
            }),
            ("GetChannelEnabled", |s| {
                let key = channel(s)?;
                read(s, |p| p.channels.contains(&key))?.into_stack(s)
            }),
            ("SetChannelEnabled", |s| {
                let key = channel(s)?;
                let v = value(s, 2)?;
                edit(s, |p| set(&mut p.channels, key, v))
            }),
            ("SetChannelKeyEnabled", |s| {
                let key = String::from_stack(s, 1)?;
                let v = value(s, 2)?;
                edit(s, |p| set(&mut p.keys, key, v))
            }),
            ("GetCharacterSettingsSaved", |s| {
                let saved = borrow_state(s)?.gameplay.tts.character_saved;
                saved.into_stack(s)
            }),
            ("MarkCharacterSettingsSaved", |s| {
                borrow_state_mut(s)?.gameplay.tts.character_saved = true;
                Ok(0)
            }),
            ("SetDefaultSettings", |s| {
                edit(s, |p| *p = Preferences::default())
            }),
        ],
    )?;
    if borrow_state(s)?.profile.source_family.is_mainline_family() {
        super::register_namespace(
            s,
            "C_TTSSettings",
            &[("ShouldOverrideMessage", should_override)],
        )?;
    }
    Ok(())
}
