// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_social_restrictions.rs, GPL-3.0-only).
use crate::{bridge::FromStack, lua_api::methods::*};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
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
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_SocialRestrictions",
        &[
            ("IsSquelched", is_squelched),
            ("IsFriendsDisabled", is_friends_disabled),
            ("IsMuted", is_muted),
            ("IsSilenced", is_silenced),
            ("CanReceiveChat", can_receive_chat),
            (
                "IsAgeVerificationRestricted",
                is_age_verification_restricted,
            ),
            ("IsChatDisabled", is_chat_disabled),
            ("IsAgeVerificationRestrictedMinor", is_age_restricted_minor),
            (
                "AcknowledgeAgeVerificationRestriction",
                acknowledge_age_restriction,
            ),
            ("AcknowledgeRegionalChatDisabled", acknowledge_regional_chat),
            ("SetChatDisabled", set_chat_disabled),
        ],
    )
}
fn is_squelched(state: &mut LuaState) -> LuaResult<u32> {
    let squelched = borrow_state(state)?
        .gameplay
        .social_restrictions
        .is_squelched;
    state.push(Val::Bool(squelched));
    Ok(1)
}

fn is_friends_disabled(state: &mut LuaState) -> LuaResult<u32> {
    let disabled = borrow_state(state)?
        .gameplay
        .social_restrictions
        .friends_disabled_byte
        != 0;
    state.push(Val::Bool(disabled));
    Ok(1)
}

fn is_muted(state: &mut LuaState) -> LuaResult<u32> {
    let muted = borrow_state(state)?.gameplay.social_restrictions.is_muted;
    state.push(Val::Bool(muted));
    Ok(1)
}

fn is_silenced(state: &mut LuaState) -> LuaResult<u32> {
    let silenced = borrow_state(state)?
        .gameplay
        .social_restrictions
        .is_silenced;
    state.push(Val::Bool(silenced));
    Ok(1)
}

fn can_receive_chat(state: &mut LuaState) -> LuaResult<u32> {
    let blocked = borrow_state(state)?
        .gameplay
        .social_restrictions
        .chat_reception_blocked;
    state.push(Val::Bool(!blocked));
    Ok(1)
}

fn is_age_verification_restricted(state: &mut LuaState) -> LuaResult<u32> {
    let restricted = borrow_state(state)?
        .gameplay
        .social_restrictions
        .age_verification_restricted;
    state.push(Val::Bool(restricted));
    Ok(1)
}

fn is_chat_disabled(state: &mut LuaState) -> LuaResult<u32> {
    let disabled = borrow_state(state)?
        .gameplay
        .social_restrictions
        .chat_disabled;
    state.push(Val::Bool(disabled));
    Ok(1)
}

fn is_age_restricted_minor(state: &mut LuaState) -> LuaResult<u32> {
    let restricted = {
        let sim = borrow_state(state)?;
        sim.gameplay.social_restrictions.age_verification_restricted
            && sim.gameplay.social_restrictions.age_verification_minor
    };
    state.push(Val::Bool(restricted));
    Ok(1)
}

fn acknowledge_age_restriction(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?
        .gameplay
        .social_restrictions
        .age_verification_acknowledged = true;
    Ok(0)
}

fn acknowledge_regional_chat(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?
        .gameplay
        .social_restrictions
        .regional_chat_disabled_acknowledged = true;
    Ok(0)
}

fn set_chat_disabled(state: &mut LuaState) -> LuaResult<u32> {
    let disabled = bool::from_stack(state, 1)?;
    borrow_state_mut(state)?
        .gameplay
        .social_restrictions
        .chat_disabled = disabled;
    Ok(0)
}
