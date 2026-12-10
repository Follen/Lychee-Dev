// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/missing_surface/club_finder.rs; Blizzard_Communities/ClubFinder.lua, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::methods::*,
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use std::collections::BTreeMap;
const STYLES: &[(u32, &str)] = &[
    (1, "playStyleDungeon"),
    (2, "playStyleRaids"),
    (3, "playStylePvp"),
    (4, "playStyleRP"),
    (5, "playStyleSocial"),
];
const RECRUITMENT: &[(u32, &str)] = &[(12, "enableListing"), (13, "maxLevelOnly")];
const APPLICANT: &[(u32, &str)] = &[
    (6, "sizeSmall"),
    (7, "sizeMedium"),
    (8, "sizeLarge"),
    (9, "roleTank"),
    (10, "roleHealer"),
    (11, "roleDps"),
    (17, "crossFaction"),
    (18, "sortRelevance"),
    (19, "sortMembers"),
    (20, "sortNewest"),
];

#[derive(Debug, Clone, Default)]
pub struct Listing {
    pub guid: String,
    pub name: String,
    pub comment: String,
    pub leader: String,
    pub members: u32,
    pub flags: u32,
    pub spec_ids: Vec<u32>,
    pub reported: bool,
    pub cross_faction: bool,
    pub emblem: i32,
    pub tabard: BTreeMap<String, u32>,
}
model_defaults! {
    #[derive(Debug)]
    pub struct Finder {
        pub applicant: u32 = 1 << 18,
        pub recruitment: u32,
        pub locale: u32,
        pub disabled_reason: i32,
        pub matching: [Vec<Listing>; 2],
        pub pending: [Vec<Listing>; 2],
        pub postings: BTreeMap<String, Posting>,
        pub subscribed_postings: BTreeMap<String, u32>,
        pub application_status: BTreeMap<String, i32>,
    }
}
#[derive(Default, Clone, Debug)]
pub struct Posting {
    pub id: u32,
    pub guild: bool,
    pub listing: Listing,
}
fn settings(s: &mut LuaState, applicant: bool) -> LuaResult<u32> {
    let host = borrow_state(s)?;
    let f = &host.gameplay.finder;
    let (mask, extra) = if applicant {
        (f.applicant, APPLICANT)
    } else {
        (f.recruitment, RECRUITMENT)
    };
    drop(host);
    let row = create_table(s);
    for &(index, key) in STYLES.iter().chain(extra) {
        table_set(s, row, key, Val::Bool(mask & (1 << index) != 0));
    }
    row.into_stack(s)
}
fn toggle(s: &mut LuaState, applicant: bool) -> LuaResult<u32> {
    lua_args!(s; idx: u32, enabled: bool);
    let bit = some_or_return!(1u32.checked_shl(idx), Ok(0));
    let mut host = borrow_state_mut(s)?;
    let f = &mut host.gameplay.finder;
    let mask = if applicant {
        &mut f.applicant
    } else {
        &mut f.recruitment
    };
    if enabled {
        *mask |= bit;
    } else {
        *mask &= !bit;
    }
    Ok(0)
}
fn listing(s: &mut LuaState, card: Listing, kind: usize) -> Val {
    let row = create_table(s);
    lua_fields!(s, row, table_set; {
        "clubFinderGUID" => &card.guid,
        "name" => &card.name,
        "comment" => &card.comment,
        "guildLeader" => &card.leader,
        "numActiveMembers" => card.members,
        "recruitmentFlags" => card.flags,
        "clubType" => (kind + 1) as f64,
        "emblemInfo" => card.emblem,
    });
    lua_fields!(s, row, {
        "isReported" => card.reported,
        "isCrossFaction" => card.cross_faction,
    });
    let spec = create_table(s);
    table_set(s, row, "recruitingSpecIds", spec);
    lua_fill_array!(s, spec, id in card.spec_ids => Val::Num(id.into()));
    let tabard = create_table(s);
    table_set(s, row, "tabardInfo", tabard);
    for (key, v) in card.tabard {
        table_set(s, tabard, &key, Val::Num(v.into()));
    }
    row
}
fn list(s: &mut LuaState, kind: usize, pending: bool) -> LuaResult<u32> {
    let host = borrow_state(s)?;
    let f = &host.gameplay.finder;
    let cards = if pending { &f.pending } else { &f.matching }[kind].clone();
    drop(host);
    let result = lua_array!(s, card in cards => listing(s, card, kind));
    result.into_stack(s)
}
fn count(s: &mut LuaState, kind: usize) -> LuaResult<u32> {
    let n = borrow_state(s)?.gameplay.finder.matching[kind].len() as u32;
    n.into_stack(s)
}
c_ns_fns! { install, "C_ClubFinder";
    "RequestSubscribedClubPostingIDs" => |s| {
        let mut host = borrow_state_mut(s)?;
        let g = &mut host.gameplay;
        g.finder.subscribed_postings = g
            .clubs
            .clubs
            .keys()
            .filter_map(|id| {
                g.finder
                    .postings
                    .get(id)
                    .map(|p| (p.listing.guid.clone(), p.id))
            })
            .collect();
        Ok(0)
    },
    "GetPostingIDFromClubFinderGUID" => sim_get!(|h, guid: String| {
        h.gameplay.finder.subscribed_postings.get(&guid).copied()
    }),
    "RequestPostingInformationFromClubId" => |s| {
        let id = String::from_stack(s, 1)?;
        let posting = borrow_state(s)?.gameplay.finder.postings.get(&id).cloned();
        if let Some(p) = posting {
            borrow_state_mut(s)?
                .gameplay
                .finder
                .subscribed_postings
                .insert(p.listing.guid, p.id);
            let kind = if p.guild { 1. } else { 2. };
            crate::lua_api::frame::event(
                s,
                "CLUB_FINDER_RECRUITMENT_POST_RETURNED",
                &[Val::Num(kind)],
            )?;
            true.into_stack(s)
        } else {
            false.into_stack(s)
        }
    },
    "GetClubRecruitmentSettings" => |s| settings(s, false),
    "GetPlayerApplicantSettings" => |s| settings(s, true),
    "SetRecruitmentSettings" => |s| toggle(s, false),
    "SetPlayerApplicantSettings" => |s| toggle(s, true),
    "SetAllRecruitmentSettings" => sim_set!(u32 => gameplay.finder.recruitment),
    "SetRecruitmentLocale" => sim_set!(u32 => gameplay.finder.locale),
    "IsListingEnabledFromFlags" => lua_get!(|s, mask: u32| mask & (1 << 12) != 0),
    "GetFocusIndexFromFlag" => lua_get!(|s, mask: u32| {
        STYLES
            .iter()
            .find(|(index, _)| mask & (1 << index) != 0)
            .map(|v| v.0)
            .unwrap_or_default()
    }),
    "GetClubFinderDisableReason" => sim_get!(gameplay.finder.disabled_reason),
    "IsEnabled" => sim_get!(gameplay.finder.disabled_reason == 0),
    "GetClubTypeFromFinderGUID" => sim_get!(|host, guid: String| {
        let f = &host.gameplay.finder;
        (0..2)
        .find(|&kind| {
            f.matching[kind]
                .iter()
                .chain(&f.pending[kind])
                .any(|c| c.guid == guid)
        })
        .map(|k| k as u32 + 1)
    }),
    "GetPlayerClubApplicationStatus" => sim_get!(|h, guid: String| {
        h.gameplay.finder.application_status.get(&guid).copied()
    }),
    "ReturnMatchingGuildList" => |s| list(s, 0, false),
    "ReturnMatchingCommunityList" => |s| list(s, 1, false),
    "PlayerRequestPendingClubsList" => lua_action!(|s, kind: u32| crate::lua_api::frame::event(
        s,
        "CLUB_FINDER_PLAYER_PENDING_LIST_RECIEVED",
        &[Val::Num(kind.into())],
    )?),
    "PlayerReturnPendingGuildsList" => |s| list(s, 0, true),
    "PlayerReturnPendingCommunitiesList" => |s| list(s, 1, true),
    "GetTotalMatchingGuildListSize" => |s| count(s, 0),
    "GetTotalMatchingCommunityListSize" => |s| count(s, 1),
}
