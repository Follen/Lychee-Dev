use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::methods::{create_table, val_to_string};
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    let family = sim(state)?.profile.source_family;
    let is_modern = family.is_mainline_family() || family == crate::SourceFamily::Forever;

    c_ns!(state, "C_ChatInfo", {
        "CancelEmote" => |_| Ok(0),
        "DropCautionaryChatMessage" => |s| {
            let num = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            sim_mut(s)?.gameplay.cautionary_messages.remove(&num);
            Ok(0)
        },
        "SendCautionaryChatMessage" => |s| {
            let num = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            sim_mut(s)?.gameplay.cautionary_messages.remove(&num);
            Ok(0)
        },
        "GetChannelInfoFromIdentifier" => get_channel_info_from_identifier,
        "GetChannelRosterInfo" => get_channel_roster_info,
        "GetChannelShortcut" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let out = if idx > 0 { format!("/{idx}") } else { String::new() };
            out.into_stack(s)
        },
        "GetChannelShortcutForChannelID" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let pos = sim(s)?
                .gameplay
                .active_chat_channels
                .iter()
                .position(|(cid, _, _, _)| *cid == id);
            let out = pos.map(|i| format!("/{}", i + 1)).unwrap_or_default();
            out.into_stack(s)
        },
        "GetChatLineSenderGUID" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let guid = sim(s)?
                .gameplay
                .chat_lines
                .get(&id)
                .map(|(_, _, g, _)| g.clone());
            guid.into_stack(s)
        },
        "GetChatLineSenderName" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let name = sim(s)?
                .gameplay
                .chat_lines
                .get(&id)
                .map(|(_, n, _, _)| n.clone());
            name.into_stack(s)
        },
        "GetChatLineText" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let text = sim(s)?
                .gameplay
                .chat_lines
                .get(&id)
                .map(|(t, _, _, _)| t.clone());
            text.into_stack(s)
        },
        "GetNumActiveChannels" => |s| {
            let n = sim(s)?.gameplay.active_chat_channels.len() as u32;
            n.into_stack(s)
        },
        "GetNumReservedChatWindows" => |s| 2_u32.into_stack(s),
        "InChatMessagingLockdown" => |s| {
            let locked = {
                let h = sim(s)?;
                h.gameplay.chat_messaging_lockdown || h.challenge_active
            };
            locked.into_stack(s)
        },
        "IsChatLineCensored" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let censored = sim(s)?
                .gameplay
                .chat_lines
                .get(&id)
                .is_some_and(|(_, _, _, c)| *c);
            censored.into_stack(s)
        },
        "UncensorChatLine" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            if let Some(entry) = sim_mut(s)?.gameplay.chat_lines.get_mut(&id) {
                entry.3 = false;
            }
            Ok(0)
        },
        "IsLoggingChat" => |s| {
            let v = sim(s)?.gameplay.chat_logging;
            v.into_stack(s)
        },
        "IsLoggingCombat" => |s| {
            let (en, adv) = {
                let h = sim(s)?;
                (h.gameplay.combat_logging, h.gameplay.combat_logging_advanced)
            };
            (en, adv).into_stack(s)
        },
        "IsTimerunningPlayer" => |s| {
            let guid = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
            let tr = {
                let h = sim(s)?;
                h.gameplay.active_timerunning_season_id != 0
                    && h.world
                        .units
                        .get("player")
                        .is_some_and(|p| p.guid == guid)
            };
            tr.into_stack(s)
        },
        "IsValidChatLine" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let valid = sim(s)?.gameplay.chat_lines.contains_key(&id);
            valid.into_stack(s)
        },
        "IsValidCombatFilterName" => |s| {
            let name = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let valid = !name.trim().is_empty()
                && name.len() <= 32
                && !name.chars().any(|c| c.is_control());
            valid.into_stack(s)
        },
        "PerformEmote" => |s| {
            let emote = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            if emote.is_empty() || sim(s)?.world.in_combat {
                return false.into_stack(s);
            }
            let target = Option::<String>::from_stack(s, 2)?.unwrap_or_default();
            let msg = if target.is_empty() {
                emote
            } else {
                format!("{emote} {target}")
            };
            let msg_val = crate::lua_api::methods::create_string(s, &msg);
            crate::lua_api::frame::event(s, "CHAT_MSG_TEXT_EMOTE", &[msg_val])?;
            true.into_stack(s)
        },
        "ReplaceIconAndGroupExpressions" => replace_icon_and_group_expressions,
        "SwapChatChannelsByChannelIndex" => |s| {
            let a = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
            let b = Option::<u32>::from_stack(s, 2)?.unwrap_or(0) as usize;
            let mut h = sim_mut(s)?;
            if a > 0 && b > 0 && a <= h.gameplay.active_chat_channels.len() && b <= h.gameplay.active_chat_channels.len() {
                h.gameplay.active_chat_channels.swap(a - 1, b - 1);
            }
            Ok(0)
        },
    })?;

    if is_modern {
        c_ns!(state, "C_ChatInfo", {
            "GetChannelRuleset" => |s| {
                let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
                let rs = idx
                    .checked_sub(1)
                    .and_then(|i| sim(s).ok()?.gameplay.active_chat_channels.get(i).map(|c| c.2))
                    .unwrap_or(0);
                rs.into_stack(s)
            },
            "GetChannelRulesetForChannelID" => |s| {
                let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let rs = sim(s)?
                    .gameplay
                    .active_chat_channels
                    .iter()
                    .find(|c| c.0 == id)
                    .map_or(0, |c| c.2);
                rs.into_stack(s)
            },
            "IsChannelRegional" => |s| {
                let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
                let reg = idx
                    .checked_sub(1)
                    .and_then(|i| sim(s).ok()?.gameplay.active_chat_channels.get(i).map(|c| c.3))
                    .unwrap_or(false);
                reg.into_stack(s)
            },
            "IsChannelRegionalForChannelID" => |s| {
                let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let reg = sim(s)?
                    .gameplay
                    .active_chat_channels
                    .iter()
                    .find(|c| c.0 == id)
                    .is_some_and(|c| c.3);
                reg.into_stack(s)
            },
            "GetClubStreamIDs" => |s| create_table(s).into_stack(s),
            "GetColorForChatType" => get_color_for_chat_type,
            "GetGeneralChannelID" => |s| {
                let id = sim(s)?
                    .gameplay
                    .active_chat_channels
                    .iter()
                    .find(|c| c.1.eq_ignore_ascii_case("General"))
                    .map_or(1, |c| c.0);
                id.into_stack(s)
            },
            "GetGeneralChannelLocalID" => |s| 1_u32.into_stack(s),
            "GetMentorChannelID" => |s| 0_u32.into_stack(s),
            "IsRegionalServiceAvailable" => |s| false.into_stack(s),
            "RequestCanLocalWhisperTarget" => |_| Ok(0),
            "ResetDefaultZoneChannels" => |_| Ok(0),
        })?;
    } else {
        c_ns!(state, "C_ChatInfo", {
            "CanReportPlayer" => |s| {
                let loc = stack_val(s, 1);
                matches!(loc, Val::Table(_)).into_stack(s)
            },
            "ReportServerLag" => |_| Ok(0),
        })?;
    }

    Ok(())
}

fn get_channel_info_from_identifier(state: &mut LuaState) -> LuaResult<u32> {
    let ident = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let found = {
        let h = sim(state)?;
        h.gameplay
            .active_chat_channels
            .iter()
            .enumerate()
            .find(|(i, (cid, name, _, _))| {
                name.eq_ignore_ascii_case(&ident)
                    || cid.to_string() == ident
                    || (i + 1).to_string() == ident
            })
            .map(|(i, (cid, name, ruleset, regional))| {
                serde_json::json!({
                    "localID": i + 1,
                    "name": name,
                    "instanceID": 0,
                    "zoneChannelID": cid,
                    "channelType": ruleset,
                    "shortcut": format!("/{}", i + 1),
                    "isRegional": regional,
                })
            })
    };
    match found {
        Some(row) => json_to_lua_value(state, row).into_stack(state),
        None => Ok(0),
    }
}

fn get_channel_roster_info(state: &mut LuaState) -> LuaResult<u32> {
    let ch_idx = Option::<u32>::from_stack(state, 1)?.unwrap_or(0) as usize;
    let roster_idx = Option::<u32>::from_stack(state, 2)?.unwrap_or(0);
    if ch_idx == 0 || roster_idx != 1 {
        return Ok(0);
    }
    let player = {
        let h = sim(state)?;
        if ch_idx > h.gameplay.active_chat_channels.len() {
            return Ok(0);
        }
        h.world
            .units
            .get("player")
            .map(|u| (u.name.clone(), u.guid.clone()))
    };
    let Some((name, guid)) = player else {
        return Ok(0);
    };
    (name, false, false, guid).into_stack(state)
}

fn get_color_for_chat_type(state: &mut LuaState) -> LuaResult<u32> {
    let kind = Option::<String>::from_stack(state, 1)?
        .unwrap_or_default()
        .to_ascii_uppercase();
    let (r, g, b) = match kind.as_str() {
        "SAY" => (1.0, 1.0, 1.0),
        "YELL" => (1.0, 0.25, 0.25),
        "PARTY" | "PARTY_LEADER" => (0.67, 0.67, 1.0),
        "RAID" | "RAID_LEADER" => (1.0, 0.5, 0.0),
        "RAID_WARNING" => (1.0, 0.28, 0.0),
        "GUILD" | "OFFICER" => (0.25, 1.0, 0.25),
        "WHISPER" | "WHISPER_INFORM" => (1.0, 0.5, 1.0),
        "SYSTEM" => (1.0, 1.0, 0.0),
        "EMOTE" | "TEXT_EMOTE" => (1.0, 0.5, 0.25),
        "INSTANCE_CHAT" | "INSTANCE_CHAT_LEADER" => (1.0, 0.5, 0.0),
        _ => (1.0, 1.0, 1.0),
    };
    lua_obj!(state, { "r" => r, "g" => g, "b" => b }).into_stack(state)
}

fn replace_icon_and_group_expressions(state: &mut LuaState) -> LuaResult<u32> {
    let mut input = Option::<String>::from_stack(state, 1)?.unwrap_or_default();
    let no_icons = Option::<bool>::from_stack(state, 2)?.unwrap_or(false);
    let _no_group = Option::<bool>::from_stack(state, 3)?.unwrap_or(false);
    if !no_icons {
        const ICONS: &[(&str, u32)] = &[
            ("{rt1}", 1),
            ("{star}", 1),
            ("{rt2}", 2),
            ("{circle}", 2),
            ("{rt3}", 3),
            ("{diamond}", 3),
            ("{rt4}", 4),
            ("{triangle}", 4),
            ("{rt5}", 5),
            ("{moon}", 5),
            ("{rt6}", 6),
            ("{square}", 6),
            ("{rt7}", 7),
            ("{cross}", 7),
            ("{rt8}", 8),
            ("{skull}", 8),
        ];
        for &(tag, id) in ICONS {
            if input.contains(tag) {
                let replacement =
                    format!("|TInterface\\TargetingFrame\\UI-RaidTargetingIcon_{id}:0|t");
                input = input.replace(tag, &replacement);
            }
        }
    }
    input.into_stack(state)
}
