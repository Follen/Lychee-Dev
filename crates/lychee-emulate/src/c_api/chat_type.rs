// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/chat_type_index.rs, GPL-3.0-only).
use crate::bridge::stack_val;
use lychee_lua_vm::{LuaApiMut, LuaResult, Val, runtime_error, vm::state::LuaState};
const CHAT_TYPE_NAMES: &[&str] = &[
    "SYSTEM",
    "SAY",
    "PARTY",
    "RAID",
    "GUILD",
    "OFFICER",
    "GUILD_DISCORD",
    "YELL",
    "WHISPER",
    "WHISPER_INFORM",
    "REPLY",
    "EMOTE",
    "TEXT_EMOTE",
    "MONSTER_SAY",
    "MONSTER_PARTY",
    "MONSTER_YELL",
    "MONSTER_WHISPER",
    "MONSTER_EMOTE",
    "CHANNEL",
    "CHANNEL_JOIN",
    "CHANNEL_LEAVE",
    "CHANNEL_LIST",
    "CHANNEL_NOTICE",
    "CHANNEL_NOTICE_USER",
    "TARGETICONS",
    "AFK",
    "DND",
    "IGNORED",
    "SKILL",
    "LOOT",
    "CURRENCY",
    "MONEY",
    "OPENING",
    "TRADESKILLS",
    "PET_INFO",
    "COMBAT_MISC_INFO",
    "COMBAT_XP_GAIN",
    "COMBAT_HONOR_GAIN",
    "COMBAT_FACTION_CHANGE",
    "BG_SYSTEM_NEUTRAL",
    "BG_SYSTEM_ALLIANCE",
    "BG_SYSTEM_HORDE",
    "RAID_LEADER",
    "RAID_WARNING",
    "RAID_BOSS_WHISPER",
    "RAID_BOSS_EMOTE",
    "QUEST_BOSS_EMOTE",
    "ENCOUNTER_EVENT",
    "FILTERED",
    "INSTANCE_CHAT",
    "INSTANCE_CHAT_LEADER",
    "RESTRICTED",
    "ACHIEVEMENT",
    "GUILD_ACHIEVEMENT",
    "PARTY_LEADER",
    "BN_WHISPER",
    "BN_WHISPER_INFORM",
    "BN_ALERT",
    "BN_BROADCAST",
    "BN_BROADCAST_INFORM",
    "BN_INLINE_TOAST_ALERT",
    "BN_INLINE_TOAST_BROADCAST",
    "BN_INLINE_TOAST_BROADCAST_INFORM",
    "BN_WHISPER_PLAYER_OFFLINE",
    "PET_BATTLE_COMBAT_LOG",
    "PET_BATTLE_INFO",
    "COMMUNITIES_CHANNEL",
    "VOICE_TEXT",
    "PING",
];

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    state.register_function("GetChatTypeIndex", get_chat_type_index)?;
    c_ns!(state, "C_ChatInfo", {
        "GetChatTypeName" => get_chat_type_name,
        "IsPartyChannelType" => is_party_channel_type,
    })?;
    let channel = crate::lua_api::sim(state)?.profile.channel;
    if matches!(
        channel,
        lychee_core::ChannelId::Ptr2 | lychee_core::ChannelId::ForeverPtr
    ) {
        c_ns!(state, "C_ChatInfo", {
            "IsSendableAddonMessageType" => is_sendable_addon_message_type,
        })?;
    }
    Ok(())
}

fn is_sendable_addon_message_type(state: &mut LuaState) -> LuaResult<u32> {
    let chat_type = crate::lua_api::methods::val_to_string(state, stack_val(state, 1))
        .unwrap_or_default()
        .to_ascii_uppercase();
    let sendable = matches!(
        chat_type.as_str(),
        "PARTY"
            | "RAID"
            | "INSTANCE_CHAT"
            | "GUILD"
            | "OFFICER"
            | "WHISPER"
            | "CHANNEL"
            | "SAY"
            | "YELL"
    );
    lua_values!(state, sendable)
}
/// Inverse of `GetChatTypeIndex`; nil for ids no chat type occupies.
fn get_chat_type_name(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Num(id) = stack_val(state, 1) else {
        return Err(runtime_error(
            "C_ChatInfo.GetChatTypeName: typeID must be a number",
        ));
    };
    let name = chat_type_name(id).map(|name| crate::lua_api::methods::create_string(state, &name));
    lua_values!(state, name.unwrap_or(Val::Nil))
}

fn chat_type_name(id: f64) -> Option<String> {
    if id.fract() != 0.0 || id < 1.0 {
        return None;
    }
    let id = id as usize;
    match id {
        1..=51 => CHAT_TYPE_NAMES.get(id - 1).map(|name| (*name).to_string()),
        52..=71 => Some(format!("CHANNEL{}", id - 51)),
        _ => CHAT_TYPE_NAMES.get(id - 21).map(|name| (*name).to_string()),
    }
}

/// Enum.ChatChannelType: PrivateParty (2) and PublicParty (3) are party channels.
fn is_party_channel_type(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Num(kind) = stack_val(state, 1) else {
        return Err(runtime_error(
            "C_ChatInfo.IsPartyChannelType: channelType must be a number",
        ));
    };
    lua_values!(state, kind == 2.0 || kind == 3.0)
}

fn get_chat_type_index(state: &mut LuaState) -> LuaResult<u32> {
    let index = match stack_val(state, 1) {
        Val::Num(_) => 0,
        Val::Str(interned) => {
            let name = state
                .gc
                .string_arena
                .get(interned)
                .map(|bytes| String::from_utf8_lossy(bytes.data()).to_ascii_uppercase())
                .unwrap_or_default();
            lookup_fixed_type(&name)
                .or_else(|| lookup_channel_type(&name))
                .unwrap_or(0)
        }
        value => {
            let got = if state.top <= state.base {
                "no value"
            } else {
                value.type_name()
            };
            return Err(runtime_error(format!(
                "bad argument #1 to 'GetChatTypeIndex' (string expected, got {got})"
            )));
        }
    };
    lua_values!(state, index)
}

fn lookup_fixed_type(name: &str) -> Option<u32> {
    if name == "SMART_WHISPER" {
        return lookup_fixed_type("WHISPER");
    }
    if name == "GUILD_ITEM_LOOTED" {
        return lookup_fixed_type("GUILD_ACHIEVEMENT");
    }
    CHAT_TYPE_NAMES
        .iter()
        .position(|candidate| *candidate == name)
        .map(chat_type_index)
}

fn lookup_channel_type(name: &str) -> Option<u32> {
    let number = name.strip_prefix("CHANNEL")?.parse::<u32>().ok()?;
    (1..=20).contains(&number).then(|| 51 + number)
}

fn chat_type_index(zero_based: usize) -> u32 {
    let index = zero_based + 1;
    if index > 51 {
        (index + 20) as u32
    } else {
        index as u32
    }
}
