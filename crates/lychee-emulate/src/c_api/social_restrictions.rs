// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_social_restrictions.rs, GPL-3.0-only).
use crate::lua_api::methods::*;
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
#[derive(Default)]
pub struct SocialRestrictionsState {
    /// INFERRED host input; false represents an unrestricted account by default.
    pub is_muted: bool,
    /// INFERRED host input; false represents an unrestricted adult account by default.
    pub age_verification_restricted: bool,
    /// INFERRED reason for the supplied age restriction, not an age determination.
    pub age_verification_minor: bool,
    pub age_verification_acknowledged: bool,
    pub regional_chat_disabled_acknowledged: bool,
    /// INFERRED host input, distinct from friends-disabled and squelch state.
    pub chat_disabled: bool,
    /// Supplied receive-chat restriction, independent of mute and send policy.
    pub chat_reception_blocked: bool,
    /// INFERRED (simulator mapping): host field standing in for the R88ap.4 settings byte; writers/events UNKNOWN.
    pub friends_disabled_byte: u8,
    /// The simulator seeds an unrestricted local player; callers can supply either value.
    pub is_squelched: bool,
    pub is_silenced: bool,
}
c_ns_fns! { install, "C_SocialRestrictions";
    "IsSquelched" => is_squelched,
    "IsFriendsDisabled" => sim_get!(gameplay.social_restrictions.friends_disabled_byte != 0),
    "IsMuted" => is_muted,
    "IsSilenced" => is_silenced,
    "CanReceiveChat" => |state| {
        let blocked = borrow_state(state)?
            .gameplay
            .social_restrictions
            .chat_reception_blocked;
        lua_values!(state, !blocked)
    },
    "IsAgeVerificationRestricted" => sim_get!(gameplay.social_restrictions.age_verification_restricted),
    "IsChatDisabled" => sim_get!(gameplay.social_restrictions.chat_disabled),
    "IsAgeVerificationRestrictedMinor" => sim_get!(|h| {
        let sim = h;
        sim.gameplay.social_restrictions.age_verification_restricted
            && sim.gameplay.social_restrictions.age_verification_minor
    }),
    "AcknowledgeAgeVerificationRestriction" => sim_set!(|h| {
        h.gameplay.social_restrictions.age_verification_acknowledged = true
    }),
    "AcknowledgeRegionalChatDisabled" => sim_set!(|h| {
        h.gameplay
            .social_restrictions
            .regional_chat_disabled_acknowledged = true
    }),
    "SetChatDisabled" => sim_set!(bool => gameplay.social_restrictions.chat_disabled),
}
fn is_squelched(state: &mut LuaState) -> LuaResult<u32> {
    lua_values!(
        state,
        borrow_state(state)?
            .gameplay
            .social_restrictions
            .is_squelched
    )
}

fn is_muted(state: &mut LuaState) -> LuaResult<u32> {
    lua_values!(
        state,
        borrow_state(state)?.gameplay.social_restrictions.is_muted
    )
}

fn is_silenced(state: &mut LuaState) -> LuaResult<u32> {
    lua_values!(
        state,
        borrow_state(state)?
            .gameplay
            .social_restrictions
            .is_silenced
    )
}
