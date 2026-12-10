// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/mod.rs, GPL-3.0-only).
pub(crate) mod guild;
mod prefixes;
use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
pub(crate) use prefixes::AddonMessagePrefixes;
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    if sim(state)?.profile.source_family.is_mainline_family() {
        crate::c_api::register_namespace(
            state,
            "C_ClubFinder",
            &[
                ("GetRecruitingClubInfoFromClubID", |s| {
                    let id = String::from_stack(s, 1)?;
                    let row = sim(s)?.gameplay.recruiting_clubs.get(&id).cloned();
                    if let Some(r) = row {
                        json_to_lua_value(s, r).into_stack(s)
                    } else {
                        Val::Nil.into_stack(s)
                    }
                }),
                ("GetPlayerApplicantLocaleFlags", |s| {
                    let n = sim(s)?.gameplay.club_locale_flags;
                    n.into_stack(s)
                }),
                ("SetPlayerApplicantLocaleFlags", |s| {
                    let flags = u32::from_stack(s, 1)?;
                    crate::lua_api::sim_mut(s)?.gameplay.club_locale_flags = flags;
                    Ok(0)
                }),
            ],
        )?;
        super::register_namespace(
            state,
            "C_Mail",
            &[("IsCommandPending", |s| {
                let pending = sim(s)?.gameplay.mail_command_pending;
                pending.into_stack(s)
            })],
        )?;
    }
    super::register_namespace(state, "C_ChatBubbles", &[("GetAllChatBubbles", bubbles)])?;
    guild::install(state)?;
    prefixes::register(state)?;
    super::register_namespace(
        state,
        "C_Club",
        &[
            ("GetInvitationCandidates", invitation_candidates),
            ("IsEnabled", |s| true.into_stack(s)),
        ],
    )?;
    super::register_namespace(
        state,
        "C_AutoComplete",
        &[
            ("GetAutoCompleteResults", get_auto_complete_results),
            ("IsRecognizedName", is_recognized_name),
            ("GetAutoCompleteRealms", realms),
        ],
    )?;
    super::register_namespace(
        state,
        "C_GuildInfo",
        &[
            ("IsGuildReputationEnabled", |s| {
                let yes = sim(s)?.gameplay.guild.reputation_enabled;
                yes.into_stack(s)
            }),
            ("AreGuildEventsEnabled", |s| {
                let yes = sim(s)?.gameplay.guild.events_enabled;
                yes.into_stack(s)
            }),
        ],
    )?;
    let family = sim(state)?.profile.source_family;
    if family.is_mainline_family() || family == crate::SourceFamily::Mists {
        super::register_namespace(
            state,
            "C_PartyInfo",
            &[
                ("IsChallengeModeActive", is_challenge_mode_active),
                ("IsPartyWalkIn", |s| {
                    let flag = sim(s)?.gameplay.group.walk_in;
                    crate::bridge::IntoStack::into_stack(flag, s)
                }),
                ("AllowedToDoPartyConversion", |s| {
                    let flag = sim(s)?.gameplay.group.allow_conversion;
                    crate::bridge::IntoStack::into_stack(flag, s)
                }),
            ],
        )?;
    }
    Ok(())
}
fn is_challenge_mode_active(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let result = Val::Bool(s.challenge_active);
    drop(s);
    result.into_stack(state)
}

fn candidates(
    state: &LuaState,
    query: &str,
    limit: usize,
    cursor: usize,
    exact: bool,
    include: u32,
    exclude: u32,
) -> LuaResult<Vec<serde_json::Value>> {
    let query: String = query
        .chars()
        .take(if cursor == 0 { usize::MAX } else { cursor })
        .collect();
    let prefix = query
        .rsplit(|ch: char| ch.is_whitespace() || ch == '/')
        .next()
        .unwrap_or("")
        .to_lowercase();
    let s = sim(state)?;
    let mut seen = std::collections::BTreeSet::new();
    let mut results = Vec::new();
    for (unit, flags, priority) in [
        ("player", 160, 6),
        ("party1", 33, 3),
        ("party2", 33, 3),
        ("party3", 33, 3),
        ("party4", 33, 3),
    ] {
        let Some(unit) = s.world.units.get(unit) else {
            continue;
        };
        let lower = unit.name.to_lowercase();
        if include & flags != 0
            && exclude & flags == 0
            && lower.starts_with(&prefix)
            && (exact || lower != prefix)
            && seen.insert(lower)
        {
            results.push(serde_json::json!({"name":unit.name,"priority":priority,"bnetID":0}));
            if results.len() == limit {
                break;
            }
        }
    }
    Ok(results)
}
fn completion(state: &mut LuaState, club: bool) -> LuaResult<u32> {
    let query = Option::<String>::from_stack(state, 1)?.unwrap_or_default();
    let limit = Option::<u32>::from_stack(state, 2)?.unwrap_or_default() as usize;
    let cursor = Option::<u32>::from_stack(state, 3)?.unwrap_or_default() as usize;
    let exact = Option::<bool>::from_stack(state, 4)?.unwrap_or(false);
    let (include, exclude) = if club {
        (1, 0)
    } else {
        (
            Option::<u32>::from_stack(state, 5)?.unwrap_or(u32::MAX),
            Option::<u32>::from_stack(state, 6)?.unwrap_or(0),
        )
    };
    let rows = candidates(state, &query, limit, cursor, exact, include, exclude)?;
    json_to_lua_value(state, rows.into()).into_stack(state)
}
fn get_auto_complete_results(state: &mut LuaState) -> LuaResult<u32> {
    completion(state, false)
}
fn invitation_candidates(state: &mut LuaState) -> LuaResult<u32> {
    match stack_val(state, 5) {
        Val::Num(_) | Val::Str(_) => completion(state, true),
        _ => Err(lychee_lua_vm::runtime_error("expected club ID")),
    }
}
fn is_recognized_name(state: &mut LuaState) -> LuaResult<u32> {
    let name = String::from_stack(state, 1)?;
    let include = Option::<u32>::from_stack(state, 2)?.unwrap_or(u32::MAX);
    let exclude = Option::<u32>::from_stack(state, 3)?.unwrap_or(0);
    let rows = candidates(state, &name, 0, 0, true, include, exclude)?;
    rows.iter()
        .any(|r| {
            r["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(&name))
        })
        .into_stack(state)
}
fn realms(state: &mut LuaState) -> LuaResult<u32> {
    json_to_lua_value(state, serde_json::json!(["EmulatedRealm"])).into_stack(state)
}

fn bubbles(state: &mut LuaState) -> LuaResult<u32> {
    use crate::lua_api::methods::*;
    let entries = sim(state)?.gameplay.chat_bubbles.clone();
    let array = create_table(state);
    state.push(array);
    for (i, b) in entries.into_iter().enumerate() {
        let row = create_table(state);
        for (key, text) in [
            ("message", b.message),
            ("sender", b.sender),
            ("chatType", b.chat_type),
        ] {
            let v = create_string(state, &text);
            table_set(state, row, key, v);
        }
        if let Some(id) = b.frame_id {
            table_set(state, row, "frameID", Val::Num(id as f64));
        }
        if let Val::Table(t) = array {
            table_set_num(state, t, (i + 1) as f64, row);
        }
    }
    Ok(1)
}
