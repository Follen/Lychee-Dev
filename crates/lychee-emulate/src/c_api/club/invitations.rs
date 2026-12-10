// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/club_self_invitations, GPL-3.0-only).
//! Supplied incoming invitations, separate from outgoing invitations and membership.
use super::build_member_info;
use super::model::Member;
use crate::lua_api::methods::{borrow_state, create_string, create_table, table_set};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

/// Non-null ClubInfo fields from ClubDocumentation.lua. Nullable metadata is absent.
#[derive(Clone, Debug)]
pub struct InvitedClub {
    pub id: String,
    pub name: String,
    pub description: String,
    pub broadcast: String,
    pub club_type: u8,
    pub avatar_id: u32,
}

/// An active-player invitation snapshot. Opaque tokens use the existing club model
/// representation; no native token encoding or service behavior is inferred here.
#[derive(Clone, Debug)]
pub struct SelfInvitation {
    pub id: String,
    pub club: InvitedClub,
    pub inviter: Member,
    pub leaders: Vec<Member>,
}

/// The documented initialized-clubs query projects only supplied active-player rows.
/// Initialization failure semantics and service refresh/events are not inferred.
pub(super) fn get_invitations_for_self(state: &mut LuaState) -> LuaResult<u32> {
    let invitations = borrow_state(state)?.gameplay.clubs.self_invitations.clone();
    lua_values!(
        state,
        lua_array!(state, invitation in invitations.iter() => build_invitation(state, invitation)),
    )
}

pub(super) fn build_invitation(state: &mut LuaState, invitation: &SelfInvitation) -> Val {
    let row = lua_obj!(state, {
        "invitationId" => create_string(state, &invitation.id),
    });
    let club = build_invited_club(state, &invitation.club);
    lua_fields!(state, row, {
        "club" => club,
        "inviter" => build_member_info(state, &invitation.inviter, invitation.club.club_type),
        "leaders" => lua_array!(state, member in invitation.leaders.iter() => build_member_info(state, member, invitation.club.club_type)),
    });
    row
}

pub(super) fn build_invited_club(state: &mut LuaState, club: &InvitedClub) -> Val {
    let table = create_table(state);
    for (field, text) in [
        ("clubId", &club.id),
        ("name", &club.name),
        ("description", &club.description),
        ("broadcast", &club.broadcast),
    ] {
        let value = create_string(state, text);
        table_set(state, table, field, value);
    }
    lua_fields!(state, table, {
        "clubType" => Val::Num(club.club_type as f64),
        "avatarId" => Val::Num(club.avatar_id as f64),
    });
    table
}
