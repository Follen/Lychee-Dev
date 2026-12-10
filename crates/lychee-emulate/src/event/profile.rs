// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/event/valid_events.rs, GPL-3.0-only).
//! Profile/epoch selection stays above the feature-neutral event crate.
use super::valid_events::{self, ValidationPolicy};
use crate::{RuntimeProfile, SourceFamily};
use lychee_core::ChannelId;

impl From<&RuntimeProfile> for ValidationPolicy {
    fn from(profile: &RuntimeProfile) -> Self {
        let mainline = profile.source_family == SourceFamily::Mainline;
        let version = profile.interface_version;
        Self {
            permissive: profile.source_family.is_classic_family(),
            forever: profile.source_family == SourceFamily::Forever,
            retail_12_0_0: mainline && version >= 120_000,
            retail_12_0_5: mainline && version >= 120_005,
            retail_12_0_7: mainline && version >= 120_007,
            retail_12_1_0: mainline && version >= 120_100,
            retail_12_1_5: mainline && version >= 120_105,
        }
    }
}

fn profile_event(name: &str, profile: &RuntimeProfile) -> bool {
    if profile.source_family.is_mainline_family() && name == "PLAYER_EQUIPED_SPELLS_CHANGED" {
        return true;
    }
    if matches!(profile.channel, ChannelId::Ptr | ChannelId::Ptr2)
        && super::ptr_documented_events::EVENTS
            .binary_search(&name)
            .is_ok()
    {
        return true;
    }
    // Additional events accepted by src/c_api/forever_startup.rs in the same revision.
    profile.source_family == SourceFamily::Forever
        && matches!(
            name,
            "SECURE_TRANSFER_CONFIRM_TAKE_MAIL_MONEY"
                | "SHARD_TRANSFER_CANCELLED"
                | "EXTERNAL_EVENT_LAUNCH_URL_RESULT"
                | "EXTERNAL_EVENT_URL_CHANGED"
                | "SOCIAL_UI_SOCIAL_QUEUE_SYSTEM_STATUS_UPDATED"
                | "SOCIAL_UI_RAID_LIST_SYSTEM_STATUS_UPDATED"
                // Selected Mainline glue consumers register these during OnLoad.
                | "CHARACTER_UNDELETE_STARTED"
                | "SUPER_DISTRICT_LIST_UPDATED"
                | "GAME_RULES_CHANGED"
                | "SKILL_LINES_CHANGED"
                // Forever 70707 GameRulesDocumentation.lua:397–401.
                | "SETTINGS_HEADER_TEXT_UPDATE"
                // Forever 70707 TransmogOutfitInfoDocumentation.lua:855.
                | "VIEWED_TRANSMOG_OUTFIT_SLOT_OPTION_CHANGED"
                | "CHAR_SELECT_BACKGROUND_MODEL_READY"
                | "CHAR_CREATE_BACKGROUND_MODEL_READY"
        )
}

pub fn is_registerable_event(name: &str, profile: &RuntimeProfile) -> bool {
    is_registerable_with_catalog(name, profile, false)
}
pub(crate) fn is_registerable_with_catalog(
    name: &str,
    profile: &RuntimeProfile,
    documented: bool,
) -> bool {
    profile_event(name, profile)
        || valid_events::registerable_with_catalog(name, profile.into(), documented)
}

pub fn is_valid_event(name: &str, profile: &RuntimeProfile) -> bool {
    profile_event(name, profile) || valid_events::is_valid_event(name, profile.into())
}
