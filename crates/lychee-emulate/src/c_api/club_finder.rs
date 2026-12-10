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
#[derive(Debug)]
pub struct Finder {
    pub applicant: u32,
    pub recruitment: u32,
    pub locale: u32,
    pub disabled_reason: i32,
    pub matching: [Vec<Listing>; 2],
    pub pending: [Vec<Listing>; 2],
    pub postings: BTreeMap<String, Posting>,
    pub subscribed_postings: BTreeMap<String, u32>,
    pub application_status: BTreeMap<String, i32>,
}
#[derive(Default, Clone, Debug)]
pub struct Posting {
    pub id: u32,
    pub guild: bool,
    pub listing: Listing,
}
impl Default for Finder {
    fn default() -> Self {
        Self {
            applicant: 1 << 18,
            recruitment: 0,
            locale: 0,
            disabled_reason: 0,
            matching: Default::default(),
            pending: Default::default(),
            postings: Default::default(),
            subscribed_postings: Default::default(),
            application_status: Default::default(),
        }
    }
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
    let idx = u32::from_stack(s, 1)?;
    let enabled = bool::from_stack(s, 2)?;
    let Some(bit) = 1u32.checked_shl(idx) else {
        return Ok(0);
    };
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
    for (key, v) in [
        ("clubFinderGUID", card.guid),
        ("name", card.name),
        ("comment", card.comment),
        ("guildLeader", card.leader),
    ] {
        let value = create_string(s, &v);
        table_set(s, row, key, value);
    }
    for (key, v) in [
        ("numActiveMembers", f64::from(card.members)),
        ("recruitmentFlags", card.flags.into()),
        ("clubType", (kind + 1) as f64),
        ("emblemInfo", card.emblem.into()),
    ] {
        table_set(s, row, key, Val::Num(v));
    }
    table_set(s, row, "isReported", Val::Bool(card.reported));
    table_set(s, row, "isCrossFaction", Val::Bool(card.cross_faction));
    let spec = create_table(s);
    table_set(s, row, "recruitingSpecIds", spec);
    for (i, id) in card.spec_ids.into_iter().enumerate() {
        super::set_table_array(s, spec, i as i64 + 1, Val::Num(id.into()));
    }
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
    let result = create_table(s);
    for (i, card) in cards.into_iter().enumerate() {
        let row = listing(s, card, kind);
        super::set_table_array(s, result, i as i64 + 1, row);
    }
    result.into_stack(s)
}
fn count(s: &mut LuaState, kind: usize) -> LuaResult<u32> {
    let n = borrow_state(s)?.gameplay.finder.matching[kind].len() as u32;
    n.into_stack(s)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_ClubFinder",
        &[
            ("RequestSubscribedClubPostingIDs", |s| {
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
            }),
            ("GetPostingIDFromClubFinderGUID", |s| {
                let guid = String::from_stack(s, 1)?;
                let id = borrow_state(s)?
                    .gameplay
                    .finder
                    .subscribed_postings
                    .get(&guid)
                    .copied();
                id.into_stack(s)
            }),
            ("RequestPostingInformationFromClubId", |s| {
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
            }),
            ("GetClubRecruitmentSettings", |s| settings(s, false)),
            ("GetPlayerApplicantSettings", |s| settings(s, true)),
            ("SetRecruitmentSettings", |s| toggle(s, false)),
            ("SetPlayerApplicantSettings", |s| toggle(s, true)),
            ("SetAllRecruitmentSettings", |s| {
                let v = u32::from_stack(s, 1)?;
                borrow_state_mut(s)?.gameplay.finder.recruitment = v;
                Ok(0)
            }),
            ("SetRecruitmentLocale", |s| {
                let v = u32::from_stack(s, 1)?;
                borrow_state_mut(s)?.gameplay.finder.locale = v;
                Ok(0)
            }),
            ("IsListingEnabledFromFlags", |s| {
                let mask = u32::from_stack(s, 1)?;
                (mask & (1 << 12) != 0).into_stack(s)
            }),
            ("GetFocusIndexFromFlag", |s| {
                let mask = u32::from_stack(s, 1)?;
                STYLES
                    .iter()
                    .find(|(index, _)| mask & (1 << index) != 0)
                    .map(|v| v.0)
                    .unwrap_or_default()
                    .into_stack(s)
            }),
            ("GetClubFinderDisableReason", |s| {
                let reason = borrow_state(s)?.gameplay.finder.disabled_reason;
                reason.into_stack(s)
            }),
            ("IsEnabled", |s| {
                let enabled = borrow_state(s)?.gameplay.finder.disabled_reason == 0;
                enabled.into_stack(s)
            }),
            ("GetClubTypeFromFinderGUID", |s| {
                let guid = String::from_stack(s, 1)?;
                let host = borrow_state(s)?;
                let f = &host.gameplay.finder;
                let kind = (0..2)
                    .find(|&kind| {
                        f.matching[kind]
                            .iter()
                            .chain(&f.pending[kind])
                            .any(|c| c.guid == guid)
                    })
                    .map(|k| k as u32 + 1);
                drop(host);
                kind.into_stack(s)
            }),
            ("GetPlayerClubApplicationStatus", |s| {
                let guid = String::from_stack(s, 1)?;
                let status = borrow_state(s)?
                    .gameplay
                    .finder
                    .application_status
                    .get(&guid)
                    .copied();
                status.into_stack(s)
            }),
            ("ReturnMatchingGuildList", |s| list(s, 0, false)),
            ("ReturnMatchingCommunityList", |s| list(s, 1, false)),
            ("PlayerRequestPendingClubsList", |s| {
                let kind = u32::from_stack(s, 1)?;
                crate::lua_api::frame::event(
                    s,
                    "CLUB_FINDER_PLAYER_PENDING_LIST_RECIEVED",
                    &[Val::Num(kind.into())],
                )?;
                Ok(0)
            }),
            ("PlayerReturnPendingGuildsList", |s| list(s, 0, true)),
            ("PlayerReturnPendingCommunitiesList", |s| list(s, 1, true)),
            ("GetTotalMatchingGuildListSize", |s| count(s, 0)),
            ("GetTotalMatchingCommunityListSize", |s| count(s, 1)),
        ],
    )
}
