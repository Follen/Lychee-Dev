//! Native `C_UnitAuras.AddAuraSound` / `RemoveAuraSound` simulation and linkage.
//!
//! Contracts verified against Blizzard `UnitAuraDocumentation.lua`,
//! `UnitAuraConstantsDocumentation.lua`, and `UnitConstantsDocumentation.lua`
//! across `retail`, `ptr`, `ptr2`, `forever`, and `forever-ptr`.

use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::lua_api::methods::{table_get, val_to_string};
use crate::lua_api::{
    RecordedSound, SimState, SoundRequest, SoundSource, ensure_namespace, sim, sim_mut,
};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuraSoundTrigger {
    Added = 0,
    ApplicationsIncreased = 1,
    Removed = 2,
}

impl AuraSoundTrigger {
    pub fn from_i32(value: i32) -> Option<Self> {
        match value {
            0 => Some(Self::Added),
            1 => Some(Self::ApplicationsIncreased),
            2 => Some(Self::Removed),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::ApplicationsIncreased => "applications_increased",
            Self::Removed => "removed",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AuraSoundRegistration {
    pub id: u32,
    pub trigger: AuraSoundTrigger,
    pub unit_token: String,
    pub spell_id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sound_file_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sound_file_id: Option<u32>,
    pub output_channel: String,
    pub throttle_seconds: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_played_sec: Option<f64>,
}

#[derive(Debug, Default)]
pub struct AuraSoundRegistry {
    next_id: u32,
    pub registrations: Vec<AuraSoundRegistration>,
}

impl AuraSoundRegistry {
    pub fn clear(&mut self) {
        self.registrations.clear();
    }

    fn add(&mut self, mut reg: AuraSoundRegistration) -> u32 {
        self.next_id = self.next_id.saturating_add(1).max(1);
        reg.id = self.next_id;
        let id = reg.id;
        self.registrations.push(reg);
        id
    }

    fn remove(&mut self, id: u32) -> bool {
        let before = self.registrations.len();
        self.registrations.retain(|r| r.id != id);
        self.registrations.len() != before
    }
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    let channel = sim(state)?.profile.channel;
    if !matches!(
        channel,
        lychee_core::ChannelId::Retail
            | lychee_core::ChannelId::Ptr
            | lychee_core::ChannelId::Ptr2
            | lychee_core::ChannelId::Forever
            | lychee_core::ChannelId::ForeverPtr
    ) {
        return Ok(());
    }

    // Install Enum.UnitAuraSoundTrigger = { Added = 0, ApplicationsIncreased = 1, Removed = 2 }.
    let enum_tbl = ensure_namespace(state, "Enum")?;
    let trigger_tbl = match table_get(state, Val::Table(enum_tbl), "UnitAuraSoundTrigger") {
        Val::Table(t) => t,
        _ => {
            let t = state.gc.alloc_table(lychee_lua_vm::vm::table::Table::new());
            let key = state.gc.intern_string_static(b"UnitAuraSoundTrigger");
            if let Some(et) = state.gc.tables.get_mut(enum_tbl) {
                et.raw_set(Val::Str(key), Val::Table(t), &state.gc.string_arena)?;
            }
            t
        }
    };
    for (name, val) in [
        ("Added", 0.0),
        ("ApplicationsIncreased", 1.0),
        ("Removed", 2.0),
    ] {
        let key = state.gc.intern_string(name.as_bytes());
        if let Some(tt) = state.gc.tables.get_mut(trigger_tbl) {
            tt.raw_set(Val::Str(key), Val::Num(val), &state.gc.string_arena)?;
        }
    }

    c_ns!(state, "C_UnitAuras", {
        "AddAuraSound" => add_aura_sound,
        "RemoveAuraSound" => remove_aura_sound,
    })
}

fn value_is_secret(state: &LuaState, val: Val) -> bool {
    lychee_lua_vm::table_security::is_secret_value(state, val)
}

fn add_aura_sound(state: &mut LuaState) -> LuaResult<u32> {
    // HasRestrictions = true: block registration during combat lockdown or active encounter.
    let restricted = {
        let host = sim(state)?;
        host.world.in_combat || host.encounter_active
    };
    if restricted {
        return Val::Nil.into_stack(state);
    }

    let trigger_val = stack_val(state, 1);
    let info_val = stack_val(state, 2);
    // SecretArguments = "AllowedWhenUntainted"
    if !lychee_lua_vm::api::state_is_secure(state)
        && (value_is_secret(state, trigger_val) || value_is_secret(state, info_val))
    {
        return Val::Nil.into_stack(state);
    }

    let Val::Num(trigger_num) = trigger_val else {
        return Val::Nil.into_stack(state);
    };
    if !trigger_num.is_finite() || trigger_num.fract() != 0.0 {
        return Val::Nil.into_stack(state);
    }
    let Some(trigger) = AuraSoundTrigger::from_i32(trigger_num as i32) else {
        return Val::Nil.into_stack(state);
    };

    let Val::Table(_) = info_val else {
        return Val::Nil.into_stack(state);
    };

    let unit_val = table_get(state, info_val, "unitToken");
    let spell_val = table_get(state, info_val, "spellID");
    let file_name_val = table_get(state, info_val, "soundFileName");
    let file_id_val = table_get(state, info_val, "soundFileID");
    let channel_val = table_get(state, info_val, "outputChannel");
    let throttle_val = table_get(state, info_val, "throttleSeconds");

    if !lychee_lua_vm::api::state_is_secure(state)
        && [
            unit_val,
            spell_val,
            file_name_val,
            file_id_val,
            channel_val,
            throttle_val,
        ]
        .into_iter()
        .any(|v| value_is_secret(state, v))
    {
        return Val::Nil.into_stack(state);
    }

    let Some(unit_token) = val_to_string(state, unit_val).filter(|s| !s.is_empty()) else {
        return Val::Nil.into_stack(state);
    };
    let Val::Num(spell_num) = spell_val else {
        return Val::Nil.into_stack(state);
    };
    if !spell_num.is_finite()
        || spell_num.fract() != 0.0
        || spell_num < 0.0
        || spell_num > u32::MAX as f64
    {
        return Val::Nil.into_stack(state);
    }
    let spell_id = spell_num as u32;

    let sound_file_name = match file_name_val {
        Val::Nil => None,
        other => match val_to_string(state, other).filter(|s| !s.is_empty()) {
            Some(s) => Some(s),
            None => return Val::Nil.into_stack(state),
        },
    };
    let sound_file_id = match file_id_val {
        Val::Nil => None,
        Val::Num(n) if n.is_finite() && n.fract() == 0.0 && n > 0.0 && n <= u32::MAX as f64 => {
            Some(n as u32)
        }
        _ => return Val::Nil.into_stack(state),
    };
    if sound_file_name.is_none() && sound_file_id.is_none() {
        return Val::Nil.into_stack(state);
    }

    let output_channel = match channel_val {
        Val::Nil => "SFX".to_owned(),
        other => val_to_string(state, other)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "SFX".to_owned()),
    };

    // throttleSeconds must be in [0, 5] inclusive; reject out-of-range or invalid values.
    let throttle_seconds = match throttle_val {
        Val::Nil => 0.0,
        Val::Num(n) if n.is_finite() && (0.0..=5.0).contains(&n) => n,
        _ => return Val::Nil.into_stack(state),
    };

    let id = sim_mut(state)?
        .gameplay
        .aura_sounds
        .add(AuraSoundRegistration {
            id: 0,
            trigger,
            unit_token,
            spell_id,
            sound_file_name,
            sound_file_id,
            output_channel,
            throttle_seconds,
            last_played_sec: None,
        });
    (id as f64).into_stack(state)
}

fn remove_aura_sound(state: &mut LuaState) -> LuaResult<u32> {
    let id_val = stack_val(state, 1);
    if !lychee_lua_vm::api::state_is_secure(state) && value_is_secret(state, id_val) {
        return Ok(0);
    }
    if let Ok(id) = u32::from_stack(state, 1) {
        sim_mut(state)?.gameplay.aura_sounds.remove(id);
    }
    Ok(0)
}

/// Evaluate and trigger any registered native aura sounds matching `(trigger, unit_token, spell_id)`.
/// Reads directly from native world state so secret auras still match their real unit & spell ID.
pub(crate) fn fire_matching(
    host: &mut SimState,
    trigger: AuraSoundTrigger,
    unit_token: &str,
    spell_id: u32,
) {
    if host
        .cvars
        .get(
            &host.world,
            host.data_provider.as_ref(),
            "Sound_EnableAllSound",
        )
        .as_deref()
        == Some("0")
    {
        return;
    }

    let now = host.clock.seconds();
    let mut fired = Vec::new();
    for reg in &mut host.gameplay.aura_sounds.registrations {
        if reg.trigger != trigger || reg.spell_id != spell_id || reg.unit_token != unit_token {
            continue;
        }
        // Per-handle independent throttle: exact boundary (e.g. 5.00s) allowed; 4.99s blocked.
        let allowed = reg
            .last_played_sec
            .is_none_or(|prev| now - prev + 1e-9 >= reg.throttle_seconds);
        if !allowed {
            continue;
        }
        reg.last_played_sec = Some(now);
        fired.push((
            reg.id,
            reg.sound_file_name.clone(),
            reg.sound_file_id,
            reg.output_channel.clone(),
        ));
    }

    for (aura_sound_id, sound_file_name, sound_file_id, channel) in fired {
        let handle = host.next_sound_handle;
        host.next_sound_handle = handle.wrapping_add(1);
        let file = sound_file_name.or_else(|| sound_file_id.map(|id| id.to_string()));
        if host.pending_sounds.len() >= 64 {
            host.pending_sounds.remove(0);
        }
        host.pending_sounds.push(SoundRequest {
            handle,
            sound_kit_id: None,
            file: file.clone(),
            channel: channel.clone(),
        });
        host.push_sound_log(RecordedSound {
            source: SoundSource::AuraSound,
            handle,
            sound_kit_id: None,
            sound_file_id,
            file,
            channel,
            clock_sec: now,
            aura_sound_id: Some(aura_sound_id),
            trigger: Some(trigger.as_str().to_owned()),
            unit_token: Some(unit_token.to_owned()),
            spell_id: Some(spell_id),
        });
    }
}
