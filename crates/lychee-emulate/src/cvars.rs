// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/cvars.rs, GPL-3.0-only).
use crate::{DataLookup, DataProvider, WorldState};
use std::collections::BTreeMap;
// Osso/wow-ui-sim: src/cvars.yaml and sim-data-profile/data/cvar_info_retail.rs.
pub(crate) const RETAIL_UI_DEFAULTS: &[(&str, &str, u32)] = &[
    ("loadDeprecationFallbacks", "1", 8),
    ("ActionButtonUseKeyDown", "1", 9),
    ("cameraDistanceMaxZoomFactor", "1.900000", 1),
    ("floatingCombatTextCombatDamage_v2", "1", 9),
    ("floatingCombatTextCombatLogPeriodicSpells_v2", "1", 9),
    ("floatingCombatTextPetMeleeDamage_v2", "1", 9),
    ("floatingCombatTextPetSpellDamage_v2", "1", 9),
    ("floatingCombatTextCombatHealing_v2", "1", 9),
    ("floatingCombatTextCombatHealingAbsorbTarget_v2", "1", 9),
    ("floatingCombatTextSpellMechanics_v2", "0", 9),
    ("floatingCombatTextSpellMechanicsOther_v2", "0", 9),
    ("WorldTextScale_v2", "1", 9),
    ("SpellQueueWindow", "400", 9),
    ("ResampleAlwaysSharpen", "0", 8),
    ("UberTooltips", "1", 9),
    ("countdownForCooldowns", "1", 9),
    ("assistedCombatHighlight", "0", 9),
    ("timeMgrUseLocalTime", "0", 9),
    ("timeMgrUseMilitaryTime", "0", 9),
    ("scriptErrors", "0", 9),
    ("taintLog", "0", 8),
    ("scriptProfile", "0", 8),
    ("nameplateMotionSpeed", "0.025", 9),
    ("nameplateTopInset", "0.08", 9),
    ("nameplateBottomInset", "0.1", 9),
    ("nameplateLargeTopInset", "0.08", 9),
    ("nameplateLargeBottomInset", "0.1", 9),
    ("nameplateOtherTopInset", "0.08", 9),
    ("nameplateOtherBottomInset", "0.1", 9),
];

/// Cross-client standard CVars present across Retail, Classic, Era, Anniversary, Forever, and Titan.
pub(crate) const STANDARD_CVAR_DEFAULTS: &[(&str, &str, u32)] = &[
    ("ActionButtonUseKeyDown", "1", 9),
    ("cameraDistanceMaxZoomFactor", "1.900000", 1),
    ("SpellQueueWindow", "400", 9),
    ("ResampleAlwaysSharpen", "0", 8),
    ("UberTooltips", "1", 9),
    ("countdownForCooldowns", "1", 9),
    ("timeMgrUseLocalTime", "0", 9),
    ("timeMgrUseMilitaryTime", "0", 9),
    ("scriptErrors", "0", 9),
    ("taintLog", "0", 8),
    ("scriptProfile", "0", 8),
    ("useUiScale", "0", 1),
    ("uiscale", "1.0", 1),
    ("colorblindMode", "0", 1),
    ("WeatherDensity", "2", 1),
    ("screenshotQuality", "3", 1),
    ("mapFade", "1", 9),
    ("rotateMinimap", "0", 9),
    ("lockActionBars", "0", 9),
    ("advancedCombatLogging", "0", 1),
    ("damageMeterEnabled", "1", 9),
    ("predictedHealth", "1", 9),
    ("SHOW_MULTI_ACTIONBAR_1", "0", 9),
    ("SHOW_MULTI_ACTIONBAR_2", "0", 9),
    ("SHOW_MULTI_ACTIONBAR_3", "0", 9),
    ("SHOW_MULTI_ACTIONBAR_4", "0", 9),
    ("ShowAllSpellRanks", "1", 9),
    ("spellBookHidePassives", "0", 9),
    ("chatMouseScroll", "1", 9),
    ("chatStyle", "im", 9),
    ("showTimestamps", "none", 9),
    ("whisperMode", "inline", 9),
    ("chatBubblesParty", "1", 9),
    ("chatBubblesRaid", "1", 9),
    ("profanityFilter", "1", 9),
    ("addonChatRestrictionsForced", "0", 8),
    ("nameplateGlobalScale", "1.0", 9),
    ("nameplateMotionSpeed", "0.025", 9),
    ("nameplateTopInset", "0.08", 9),
    ("nameplateBottomInset", "0.1", 9),
    ("nameplateLargeTopInset", "0.08", 9),
    ("nameplateLargeBottomInset", "0.1", 9),
    ("nameplateOtherTopInset", "0.08", 9),
    ("nameplateOtherBottomInset", "0.1", 9),
    ("clampTargetNameplateToScreen", "0", 9),
    ("UnitNameFriendlyPlayerName", "1", 9),
    ("ShowClassColorInNameplate", "1", 9),
    ("ShowClassColorInFriendlyNameplate", "1", 9),
    ("nameplateShowFriends", "0", 9),
    ("nameplateShowOnlyNames", "0", 9),
    ("nameplateShowFriendlyPets", "0", 9),
    ("nameplateShowFriendlyMinions", "0", 9),
    ("nameplateShowFriendlyTotems", "0", 9),
    ("nameplateShowFriendlyGuardians", "0", 9),
    ("nameplateShowPersonalCooldowns", "0", 9),
    ("ShowNamePlateLoseAggroFlash", "1", 9),
    ("Sound_EnableAllSound", "1", 1),
    ("Sound_EnableSFX", "1", 1),
    ("Sound_EnableMusic", "1", 1),
    ("Sound_EnableAmbience", "1", 1),
    ("Sound_MasterVolume", "1.0", 1),
    ("Sound_SFXVolume", "1.0", 1),
    ("Sound_MusicVolume", "0.4", 1),
    ("Sound_AmbienceVolume", "0.6", 1),
    ("Sound_DialogVolume", "1.0", 1),
    ("showTutorials", "1", 9),
    ("questPOI", "1", 9),
    ("showQuestTrackingTooltips", "1", 9),
    ("SoftTargetInteract", "1", 9),
    ("SoftTargetNameplateInteract", "0", 9),
    ("SoftTargetIconGameObject", "0", 9),
];

/// Runtime registrations store defaults. The world's map owns current overrides.
#[derive(Default)]
pub struct CVarStorage {
    pub temporary: BTreeMap<String, String>,
    defaults: BTreeMap<String, (String, String)>,
    epoch: std::cell::Cell<u64>,
}
impl CVarStorage {
    pub fn register(&mut self, name: &str, default: &str) {
        self.defaults
            .entry(name.to_ascii_lowercase())
            .or_insert_with(|| (name.to_owned(), default.to_owned()));
    }
    pub(crate) fn is_registered(&self, name: &str) -> bool {
        self.defaults.contains_key(&name.to_ascii_lowercase())
    }
    pub(crate) fn names(&self, world: &WorldState) -> Vec<String> {
        let mut names: BTreeMap<_, _> = world
            .cvars
            .keys()
            .map(|name| (name.to_ascii_lowercase(), name.clone()))
            .collect();
        names.extend(
            self.defaults
                .iter()
                .map(|(key, (name, _))| (key.clone(), name.clone())),
        );
        names.into_values().collect()
    }
    pub fn default_value(&self, provider: &dyn DataProvider, name: &str) -> Option<String> {
        self.defaults
            .get(&name.to_ascii_lowercase())
            .map(|(_, value)| value.clone())
            .or_else(|| match provider.cvar_meta(name) {
                DataLookup::Found { value, .. } => Some(value.default_value),
                _ => match name.to_ascii_lowercase().as_str() {
                    "partybackgroundopacity" => Some("0.500000".to_owned()),
                    "encountertimelineenabled" => Some("1".into()),
                    "encountertimelinehideforotherroles" => Some("0".into()),
                    "encountertimelinehidelongcountdowns" => Some("0".into()),
                    "encountertimelinehidequeuedcountdowns" => Some("0".into()),
                    "encountertimelinehighlightduration" => Some("5000".into()),
                    "encountertimelineiconographyenabled" => Some("1".into()),
                    "encountertimelineiconographyhiddenmask" => Some("\x01".into()),
                    "encountertimelineshowsequencecount" => Some("0".into()),
                    "userfontscale" => Some("1".into()),
                    "worldmapopacity" => Some("1".into()),
                    "nameplatecastbardisplay" => Some("\x02[".into()),
                    "nameplatedebuffpadding" => Some("0".into()),
                    "nameplateenemynpcauradisplay" => Some("\x02C".into()),
                    "nameplateenemyplayerauradisplay" => Some("\x02C".into()),
                    "nameplatefriendlyplayerauradisplay" => Some("\x02C".into()),
                    "nameplategameobjectmaxdistance" => Some("30.000000".into()),
                    "nameplateinfodisplay" => Some("\x02D".into()),
                    "nameplatehorizontalscale" => Some("1".into()),
                    "nameplateverticalscale" => Some("1".into()),
                    "nameplatelargerscale" => Some("1.200000".into()),
                    "nameplatemaxalpha" => Some("1.000000".into()),
                    "nameplatemaxalphadistance" => Some("40.000000".into()),
                    "nameplatemaxdistance" => Some("60.000000".into()),
                    "nameplatemaxscale" => Some("1.000000".into()),
                    "nameplatemaxscaledistance" => Some("10.000000".into()),
                    "nameplateminalpha" => Some("0.600000".into()),
                    "nameplateminalphadistance" => Some("10.000000".into()),
                    "nameplateminscale" => Some("0.800000".into()),
                    "nameplateminscaledistance" => Some("10.000000".into()),
                    "nameplateoccludedalphamult" => Some("0.400000".into()),
                    "nameplateotheratbase" => Some("0".into()),
                    "nameplateoverlaph" => Some("0.800000".into()),
                    "nameplateoverlapv" => Some("1.100000".into()),
                    "nameplateplayerlargerscale" => Some("1.800000".into()),
                    "nameplateplayermaxdistance" => Some("60.000000".into()),
                    "nameplateselectedalpha" => Some("1.000000".into()),
                    "nameplateselectedscale" => Some("1.200000".into()),
                    "nameplateselfalpha" => Some("0.750000".into()),
                    "nameplateshowall" => Some("0".into()),
                    "nameplateshowcastbars" => Some("1".into()),
                    "nameplateshowclasscolor" => Some("1".into()),
                    "nameplateshowdebuffsonfriendly" => Some("1".into()),
                    "nameplateshowenemies" => Some("1".into()),
                    "nameplateshowenemyguardians" => Some("0".into()),
                    "nameplateshowenemyminions" => Some("0".into()),
                    "nameplateshowenemyminus" => Some("1".into()),
                    "nameplateshowenemypets" => Some("0".into()),
                    "nameplateshowenemytotems" => Some("0".into()),
                    "nameplateshowfriendlyclasscolor" => Some("1".into()),
                    "nameplateshowfriendlynpcs" => Some("0".into()),
                    "nameplateshowfriendlyplayerguardians" => Some("0".into()),
                    "nameplateshowfriendlyplayerminions" => Some("0".into()),
                    "nameplateshowfriendlyplayerpets" => Some("0".into()),
                    "nameplateshowfriendlyplayers" => Some("0".into()),
                    "nameplateshowfriendlyplayertotems" => Some("0".into()),
                    "nameplateshowoffscreen" => Some("0".into()),
                    "nameplateshowonlynameforfriendlyplayerunits" => Some("0".into()),
                    "nameplateshowself" => Some("0".into()),
                    "nameplatesimplifiedscale" => Some("0.300000".into()),
                    "nameplatesimplifiedtypes" => Some("\x02".into()),
                    "nameplatesize" => Some("1".into()),
                    "nameplatestackingtypes" => Some("\x02".into()),
                    "nameplatestyle" => Some("0".into()),
                    "nameplatetargetbehindmaxdistance" => Some("0.100000".into()),
                    "nameplatetargetradialposition" => Some("0".into()),
                    "nameplatethreatdisplay" => Some("\x02".into()),
                    "nameplateuseclasscolorforfriendlyplayerunitnames" => Some("0".into()),
                    "spellactivationoverlayopacity" => Some("0.650000".into()),
                    "nameplateaurascale" => Some("1.000000".into()),
                    "gamepadpossessbaroverride" => Some("4".into()),
                    "gamepadstancebaroverride" => Some("3".into()),
                    "lasttalkedtogm" => Some(String::new()),
                    "timemgralarmtime" => Some("0".into()),
                    "flaggedtutorials" => Some(String::new()),
                    "threatwarning" => Some("3".to_owned()),
                    "contrast" => Some("50".to_owned()),
                    "brightness" => Some("50".to_owned()),
                    "gamma" => Some("1.0".to_owned()),
                    "colorblindsimulator" => Some("0".to_owned()),
                    "colorblindweaknessfactor" => Some("0.5".to_owned()),
                    _ => STANDARD_CVAR_DEFAULTS
                        .iter()
                        .find(|(key, _, _)| key.eq_ignore_ascii_case(name))
                        .map(|(_, value, _)| (*value).to_owned()),
                },
            })
    }
    pub fn get(
        &self,
        world: &WorldState,
        provider: &dyn DataProvider,
        name: &str,
    ) -> Option<String> {
        if let Some(value) = self.temporary.get(&name.to_ascii_lowercase()) {
            return Some(value.clone());
        }
        world
            .cvars
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
            .or_else(|| self.default_value(provider, name))
    }
    pub fn set(&self, world: &mut WorldState, name: &str, value: String) {
        self.epoch.set(self.epoch.get().wrapping_add(1));
        if let Some((_, v)) = world
            .cvars
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
        {
            *v = value;
        } else {
            world.cvars.insert(name.to_owned(), value);
        }
    }
    pub fn epoch(&self) -> u64 {
        self.epoch.get()
    }
    pub fn bool_value(value: &str) -> bool {
        cached_integer_nonzero(value)
    }
}
/// Hex selection precedes whitespace/sign handling in the native cache parser.
fn cached_integer_nonzero(value: &str) -> bool {
    let (digits, radix) = if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        (hex, 16)
    } else {
        let trimmed = value.trim_start_matches(|ch: char| ch.is_ascii_whitespace());
        (
            trimmed
                .strip_prefix('+')
                .or_else(|| trimmed.strip_prefix('-'))
                .unwrap_or(trimmed),
            10,
        )
    };
    digits
        .chars()
        .map_while(|ch| ch.to_digit(radix))
        .any(|digit| digit != 0)
}

#[test]
fn native_cached_integer_truth_prefixes() {
    for value in ["-1", "+1", " 8", "08", "8 ", "8junk", "0x10", "0Xf"] {
        assert!(cached_integer_nonzero(value), "{value:?}");
    }
    for value in [
        "-0", "+0x10", "-0x10", " 0x10", "+ 1", "true", "false", "junk", "0x0junk",
    ] {
        assert!(!cached_integer_nonzero(value), "{value:?}");
    }
}
