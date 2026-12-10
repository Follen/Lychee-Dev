// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_calendar/editable_access.rs, GPL-3.0-only).
//! Local authority for edits to the separately supplied Calendar event.
use super::existing_guid_for_unit;
use crate::SimState;

pub(super) fn can_edit(host: &SimState) -> bool {
    let policy = &host.gameplay.calendar.context_policy;
    policy.editable.as_ref().is_some_and(|event| {
        if event.category_flags & 0x40 != 0 {
            policy.announcement_edit_allowed
        } else {
            has_local_authority(host)
        }
    })
}

/// INFERRED: native self-invites require nonzero GUID type bits. Every valid GUID kind
/// has a nonzero type field and an empty GUID is zero, so a present player GUID maps
/// to that condition.
pub(super) fn local_player_guid(host: &SimState) -> Option<String> {
    existing_guid_for_unit(host, "player")
}

pub(super) fn has_local_authority(host: &SimState) -> bool {
    host.gameplay
        .calendar
        .context_policy
        .editable
        .as_ref()
        .is_some_and(|event| {
            event.local_edit_credential.is_some_and(|id| id != 0)
                || existing_guid_for_unit(host, "player")
                    .as_deref()
                    .is_some_and(|id| !id.is_empty() && id == event.creator_identity)
        })
}
