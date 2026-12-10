use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{sim, sim_mut},
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct CombatAudio {
    pub enabled: bool,
    pub throttles: BTreeMap<i32, f64>,
    pub speed: f64,
    pub volumes: BTreeMap<i32, f64>,
    pub voices: BTreeMap<i32, i32>,
    pub spec_settings: BTreeMap<(u32, i32), f64>,
    pub formats: BTreeMap<(i32, i32), f64>,
    pub targets: BTreeSet<String>,
    pub last_utterance: u32,
    pub utterances: Vec<Utterance>,
}
pub struct Utterance {
    pub id: u32,
    pub category: i32,
    pub text: String,
    pub overlap: bool,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_CombatAudioAlert",
        &[
            ("GetThrottle", |s| {
                let id = i32::from_stack(s, 1)?;
                let throttle = sim(s)?
                    .gameplay
                    .combat_audio
                    .throttles
                    .get(&id)
                    .copied()
                    .unwrap_or_default();
                throttle.into_stack(s)
            }),
            ("SetThrottle", |s| {
                let id = i32::from_stack(s, 1)?;
                let value = f64::from_stack(s, 2)?;
                sim_mut(s)?
                    .gameplay
                    .combat_audio
                    .throttles
                    .insert(id, value);
                true.into_stack(s)
            }),
            ("IsEnabled", |s| {
                let h = sim(s)?;
                let v = h.gameplay.combat_audio.enabled
                    || h.cvars
                        .get(&h.world, &*h.data_provider, "CAAEnabled")
                        .is_some_and(|v| crate::cvars::CVarStorage::bool_value(&v));
                drop(h);
                v.into_stack(s)
            }),
            ("GetSpecSetting", |s| {
                let setting = i32::from_stack(s, 1)?;
                let h = sim(s)?;
                let key = (h.gameplay.talents.active_spec, setting);
                let v = h
                    .gameplay
                    .combat_audio
                    .spec_settings
                    .get(&key)
                    .copied()
                    .unwrap_or_default();
                drop(h);
                v.into_stack(s)
            }),
            ("SetSpecSetting", |s| {
                let setting = i32::from_stack(s, 1)?;
                let value = f64::from_stack(s, 2)?;
                let mut h = sim_mut(s)?;
                let key = (h.gameplay.talents.active_spec, setting);
                h.gameplay.combat_audio.spec_settings.insert(key, value);
                drop(h);
                true.into_stack(s)
            }),
            ("SpeakText", |s| {
                let text = String::from_stack(s, 1)?;
                let category = i32::from_stack(s, 2)?;
                let overlap = Option::<bool>::from_stack(s, 3)?.unwrap_or(true);
                let mut h = sim_mut(s)?;
                let audio = &mut h.gameplay.combat_audio;
                if !audio.enabled || text.is_empty() {
                    return Ok(0);
                }
                let id = audio
                    .last_utterance
                    .checked_add(1)
                    .ok_or_else(|| lychee_lua_vm::runtime_error("utterance ID overflow"))?;
                audio.last_utterance = id;
                audio.utterances.push(Utterance {
                    id,
                    category,
                    text,
                    overlap,
                });
                drop(h);
                id.into_stack(s)
            }),
            ("AddToKnownTargetingList", |s| {
                let unit = String::from_stack(s, 1)?;
                let mut h = sim_mut(s)?;
                let added = if let Some(guid) = h.world.units.get(&unit).map(|u| u.guid.clone()) {
                    h.gameplay.combat_audio.targets.insert(guid)
                } else {
                    false
                };
                drop(h);
                added.into_stack(s)
            }),
            ("RemoveFromKnownTargetingList", |s| {
                let unit = String::from_stack(s, 1)?;
                let mut h = sim_mut(s)?;
                let removed = if let Some(guid) = h.world.units.get(&unit).map(|u| u.guid.clone()) {
                    h.gameplay.combat_audio.targets.remove(&guid)
                } else {
                    false
                };
                drop(h);
                removed.into_stack(s)
            }),
            ("GetSpeakerSpeed", |s| {
                let speed = sim(s)?.gameplay.combat_audio.speed;
                speed.into_stack(s)
            }),
            ("SetSpeakerSpeed", |s| {
                let speed = f64::from_stack(s, 1)?;
                sim_mut(s)?.gameplay.combat_audio.speed = speed;
                Ok(0)
            }),
            ("GetFormatSetting", |s| {
                let key = (i32::from_stack(s, 1)?, i32::from_stack(s, 2)?);
                let v = sim(s)?
                    .gameplay
                    .combat_audio
                    .formats
                    .get(&key)
                    .copied()
                    .unwrap_or_default();
                v.into_stack(s)
            }),
            ("SetFormatSetting", |s| {
                let key = (i32::from_stack(s, 1)?, i32::from_stack(s, 2)?);
                let v = f64::from_stack(s, 3)?;
                sim_mut(s)?.gameplay.combat_audio.formats.insert(key, v);
                true.into_stack(s)
            }),
        ],
    )
}
