// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/hot_literals.rs, GPL-3.0-only).
//! Static Lua literals pre-interned during UI startup. The order of each
//! category defines its handle indices and must agree with compiled consumers.

/// Bump when a whitelist change invalidates previously indexed consumers.
pub const WHITELIST_VERSION: u32 = 1;

pub const HOT_GLOBALS: &[&[u8]] = &[
    b"_G",
    b"UIParent",
    b"WorldFrame",
    b"GameTooltip",
    b"UIErrorsFrame",
    b"ChatFrame1",
    b"MainMenuBar",
    b"MainActionBar",
    b"PlayerFrame",
    b"TargetFrame",
    b"MinimapCluster",
    b"Minimap",
    b"SettingsPanel",
    b"PlayerSpellsFrame",
    b"QuestFrame",
    b"GossipFrame",
    b"MerchantFrame",
    b"CharacterFrame",
    b"FriendsFrame",
    b"LFGListFrame",
    b"Constants",
    // Blizzard "util" globals that load early and are called from many
    // addons' OnLoad handlers.
    b"Mixin",
    b"CreateFromMixins",
    b"CreateFrame",
    b"CopyTable",
    b"Clamp",
    b"SetParentFrameLevel",
    b"GetTime",
    b"GetCVar",
    b"SetCVar",
    b"SecureHandlerExecute",
    b"securecall",
    b"issecure",
    b"issecurevariable",
    b"hooksecurefunc",
];

/// API namespaces read during startup.
pub const HOT_NAMESPACES: &[&[u8]] = &[
    b"Enum",
    b"Constants",
    // C_* namespaces, alphabetized. Additions here are an ABI bump candidate.
    b"C_AchievementInfo",
    b"C_ActionBar",
    b"C_AddOns",
    b"C_AdventureMap",
    b"C_AreaPoiInfo",
    b"C_AuctionHouse",
    b"C_Bank",
    b"C_BattleNet",
    b"C_BehavioralMessaging",
    b"C_CVar",
    b"C_CampaignInfo",
    b"C_CharacterCreation",
    b"C_CharacterServices",
    b"C_ChatBubbles",
    b"C_ChatInfo",
    b"C_ChromieTime",
    b"C_ClassColor",
    b"C_ClassTrial",
    b"C_Club",
    b"C_ClubFinder",
    b"C_Commentator",
    b"C_Console",
    b"C_Container",
    b"C_ContributionCollector",
    b"C_Covenants",
    b"C_CreatureInfo",
    b"C_CurrencyInfo",
    b"C_DateAndTime",
    b"C_DeathRecap",
    b"C_DelvesUI",
    b"C_DurationUtil",
    b"C_EncounterJournal",
    b"C_EquipmentSet",
    b"C_EventUtils",
    b"C_FogOfWar",
    b"C_FriendList",
    b"C_GMTicketInfo",
    b"C_GameRules",
    b"C_Garrison",
    b"C_GossipInfo",
    b"C_GuildInfo",
    b"C_Heirloom",
    b"C_Housing",
    b"C_InvasionInfo",
    b"C_IslandsQueue",
    b"C_Item",
    b"C_ItemSocketInfo",
    b"C_ItemUpgrade",
    b"C_LFGInfo",
    b"C_LFGList",
    b"C_Loot",
    b"C_LootHistory",
    b"C_LootJournal",
    b"C_Mail",
    b"C_Map",
    b"C_MapExplorationInfo",
    b"C_MerchantFrame",
    b"C_ModelInfo",
    b"C_MountJournal",
    b"C_Navigation",
    b"C_NewItems",
    b"C_PaperDollInfo",
    b"C_PartyInfo",
    b"C_PartyPose",
    b"C_PetBattles",
    b"C_PetInfo",
    b"C_PetJournal",
    b"C_PhotoSharing",
    b"C_PlayerInfo",
    b"C_ProfSpecs",
    b"C_PvP",
    b"C_QuestLine",
    b"C_QuestLog",
    b"C_RaidLocks",
    b"C_RecruitAFriend",
    b"C_Reputation",
    b"C_ScenarioInfo",
    b"C_ScriptedAnimations",
    b"C_Seasons",
    b"C_SharedCharacterServices",
    b"C_Social",
    b"C_Soulbinds",
    b"C_Spell",
    b"C_SpellBook",
    b"C_StorePublic",
    b"C_SummonInfo",
    b"C_System",
    b"C_TaskQuest",
    b"C_Texture",
    b"C_Timer",
    b"C_TooltipInfo",
    b"C_ToyBox",
    b"C_TradeSkillUI",
    b"C_Transmog",
    b"C_Tutorial",
    b"C_UI",
    b"C_UIWidgetManager",
    b"C_UnitAuras",
    b"C_VideoOptions",
    b"C_VoiceChat",
    b"C_WowEntitlementInfo",
    b"C_WowTokenSecure",
    b"C_ZoneAbility",
];

pub const FRAME_METHOD_SET_TEXT: &str = "SetText";

/// Frame methods used during startup and XML loading.
pub const HOT_FRAME_METHODS: &[&[u8]] = &[
    // Identity / lifecycle.
    b"GetName",
    b"GetObjectType",
    b"IsObjectType",
    b"GetID",
    b"SetID",
    b"Hide",
    b"Show",
    b"IsShown",
    b"IsVisible",
    b"SetShown",
    // Layout / geometry.
    b"SetPoint",
    b"SetAllPoints",
    b"ClearAllPoints",
    b"GetPoint",
    b"GetNumPoints",
    b"SetWidth",
    b"SetHeight",
    b"GetWidth",
    b"GetHeight",
    b"SetSize",
    b"GetSize",
    b"GetRect",
    b"GetScaledRect",
    b"GetLeft",
    b"GetRight",
    b"GetTop",
    b"GetBottom",
    b"GetCenter",
    b"SetScale",
    b"GetScale",
    b"SetFrameStrata",
    b"GetFrameStrata",
    b"SetFrameLevel",
    b"GetFrameLevel",
    // Script dispatch.
    b"SetScript",
    b"GetScript",
    b"HookScript",
    b"RegisterEvent",
    b"UnregisterEvent",
    b"UnregisterAllEvents",
    b"IsEventRegistered",
    b"RegisterForDrag",
    b"RegisterForClicks",
    // Parent / children.
    b"GetParent",
    b"SetParent",
    b"GetChildren",
    b"GetNumChildren",
    b"GetRegions",
    b"GetNumRegions",
    // Attributes.
    b"SetAttribute",
    b"GetAttribute",
    // Visuals.
    b"SetAlpha",
    b"GetAlpha",
    FRAME_METHOD_SET_TEXT.as_bytes(),
    b"GetText",
    b"SetFont",
    b"SetFontObject",
    b"GetFontObject",
    b"SetTexture",
    b"GetTexture",
    b"SetAtlas",
    b"GetAtlas",
    b"SetTexCoord",
    b"SetVertexColor",
    b"SetColorTexture",
    b"SetDesaturated",
    b"SetDrawLayer",
    b"GetDrawLayer",
    b"CreateTexture",
    b"CreateFontString",
    b"CreateLine",
    b"CreateAnimationGroup",
];

// Generate the named literals, their public indices, and the indexed byte
// slice from a single ordered list. Some categories start with unnamed keys.
macro_rules! named_keys {
    ($keys:ident, $indices:ident, [$($prefix:literal),*]; $($constant:ident, $index:ident => $text:literal;)+) => {
        $(pub const $constant: &str = $text;)+
        pub const $keys: &[&[u8]] = &[$($prefix,)* $($constant.as_bytes(),)+];

        pub mod $indices {
            const PREFIX: &[&[u8]] = &[$($prefix),*];
            named_keys!(@indices PREFIX.len(); $($index),+);
        }
    };
    (@indices $next:expr; $head:ident $(, $tail:ident)*) => {
        pub const $head: usize = $next;
        named_keys!(@indices $head + 1; $($tail),*);
    };
    (@indices $next:expr;) => {};
}

named_keys! {
    HOT_METATABLE_KEYS, metatable_idx, [];
    METATABLE_INDEX, INDEX => "__index";
    METATABLE_NEWINDEX, NEWINDEX => "__newindex";
    METATABLE_TOSTRING, TOSTRING => "__tostring";
    METATABLE_GC, GC => "__gc";
    METATABLE_EQ, EQ => "__eq";
    METATABLE_LT, LT => "__lt";
    METATABLE_LE, LE => "__le";
    METATABLE_ADD, ADD => "__add";
    METATABLE_SUB, SUB => "__sub";
    METATABLE_MUL, MUL => "__mul";
    METATABLE_DIV, DIV => "__div";
    METATABLE_MOD, MOD => "__mod";
    METATABLE_POW, POW => "__pow";
    METATABLE_UNM, UNM => "__unm";
    METATABLE_CONCAT, CONCAT => "__concat";
    METATABLE_LEN, LEN => "__len";
    METATABLE_CALL, CALL => "__call";
    METATABLE_METATABLE, METATABLE => "__metatable";
    REGISTRY_RILUA_FRAME_MT, RILUA_FRAME_MT => "__rilua_frame_mt";
    REGISTRY_RILUA_FRAME_REFS, RILUA_FRAME_REFS => "__rilua_frame_refs";
    REGISTRY_SIM_PRINT, SIM_PRINT => "__sim_print";
    REGISTRY_SECUREENV, SECUREENV => "__secureenv";
    REGISTRY_CVARS, CVARS => "__cvars";
    REGISTRY_ORIGINAL_STRING_FORMAT, ORIGINAL_STRING_FORMAT => "__original_string_format";
}

named_keys! {
    HOT_LOADER_SENTINELS, loader_sentinel_idx, [b"getfenv", b"setfenv", b"MARK_SECURE_PROBE", b"from-secureenv"];
    TEMPLATE_INLINE_FUNCTION_NOARGS, TEMPLATE_INLINE_FUNCTION_NOARGS => "template-inline-function-noargs";
    TEMPLATE_INLINE_FUNCTION_SELF_ID, TEMPLATE_INLINE_FUNCTION_SELF_ID => "template-inline-function-self-id";
    TEMPLATE_INLINE_FUNCTION_EVENT_VARARGS, TEMPLATE_INLINE_FUNCTION_EVENT_VARARGS => "template-inline-function-event-varargs";
    TEMPLATE_INLINE_FUNCTION_BUTTON, TEMPLATE_INLINE_FUNCTION_BUTTON => "template-inline-function-button";
    TEMPLATE_INLINE_FUNCTION_ELAPSED, TEMPLATE_INLINE_FUNCTION_ELAPSED => "template-inline-function-elapsed";
    TEMPLATE_INLINE_FUNCTION_SELF_STRING, TEMPLATE_INLINE_FUNCTION_SELF_STRING => "template-inline-function-self-string";
    TEMPLATE_INLINE_FUNCTION_STRING_ARG, TEMPLATE_INLINE_FUNCTION_STRING_ARG => "template-inline-function-string-arg";
    TEMPLATE_INLINE_FUNCTION_GLOBAL_ARG, TEMPLATE_INLINE_FUNCTION_GLOBAL_ARG => "template-inline-function-global-arg";
    TEMPLATE_INLINE_FUNCTION_TWO_GLOBAL_ARGS, TEMPLATE_INLINE_FUNCTION_TWO_GLOBAL_ARGS => "template-inline-function-two-global-args";
    TEMPLATE_GLOBAL_METHOD_HANDLER, TEMPLATE_GLOBAL_METHOD_HANDLER => "template-global-method-handler";
}

/// Total count of whitelisted literals, sum of all category slices.
pub const HOT_LITERAL_COUNT: usize = HOT_GLOBALS.len()
    + HOT_NAMESPACES.len()
    + HOT_FRAME_METHODS.len()
    + HOT_METATABLE_KEYS.len()
    + HOT_LOADER_SENTINELS.len();

use lychee_lua_vm::vm::gc::arena::GcRef;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::vm::string::LuaString;

/// The static intern cache keeps these handles rooted for the VM's lifetime.
#[derive(Clone)]
pub struct HotLiteralHandles {
    globals: Box<[GcRef<LuaString>]>,
    namespaces: Box<[GcRef<LuaString>]>,
    frame_methods: Box<[GcRef<LuaString>]>,
    metatable_keys: Box<[GcRef<LuaString>]>,
    loader_sentinels: Box<[GcRef<LuaString>]>,
}

impl HotLiteralHandles {
    /// Total number of handles stored, across all categories. Always equal
    /// to [`HOT_LITERAL_COUNT`] after a successful [`install`].
    pub fn len(&self) -> usize {
        self.globals.len()
            + self.namespaces.len()
            + self.frame_methods.len()
            + self.metatable_keys.len()
            + self.loader_sentinels.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Indexed handle for [`HOT_GLOBALS`]. Panics on out-of-range index.
    pub fn global(&self, index: usize) -> GcRef<LuaString> {
        self.globals[index]
    }

    /// Indexed handle for [`HOT_NAMESPACES`]. Panics on out-of-range index.
    pub fn namespace(&self, index: usize) -> GcRef<LuaString> {
        self.namespaces[index]
    }

    /// Indexed handle for [`HOT_FRAME_METHODS`]. Panics on out-of-range index.
    pub fn frame_method(&self, index: usize) -> GcRef<LuaString> {
        self.frame_methods[index]
    }

    /// Indexed handle for [`HOT_METATABLE_KEYS`]. Panics on out-of-range index.
    pub fn metatable_key(&self, index: usize) -> GcRef<LuaString> {
        self.metatable_keys[index]
    }

    /// Indexed handle for [`HOT_LOADER_SENTINELS`]. Panics on out-of-range index.
    pub fn loader_sentinel(&self, index: usize) -> GcRef<LuaString> {
        self.loader_sentinels[index]
    }
}

/// Index constants into [`HOT_FRAME_METHODS`]. Grows as builder call
/// sites hardcode a method name and opt into the named constant.
pub mod frame_method_idx {
    /// Position of `b"SetText"` in [`super::HOT_FRAME_METHODS`].
    pub const SET_TEXT: usize = 53;
}

/// Installs the whitelist in the VM's static intern cache.
pub struct HotLiteralRegistry;

impl HotLiteralRegistry {
    /// Pre-intern every entry in the whitelist via
    /// `state.gc.intern_string_static(&'static [u8])`. Returns a
    /// [`HotLiteralHandles`] populated with the resulting handles in the
    /// same order as each category slice.
    pub fn install(state: &mut LuaState) -> HotLiteralHandles {
        HotLiteralHandles {
            globals: Self::intern_all(state, HOT_GLOBALS),
            namespaces: Self::intern_all(state, HOT_NAMESPACES),
            frame_methods: Self::intern_all(state, HOT_FRAME_METHODS),
            metatable_keys: Self::intern_all(state, HOT_METATABLE_KEYS),
            loader_sentinels: Self::intern_all(state, HOT_LOADER_SENTINELS),
        }
    }

    fn intern_all(state: &mut LuaState, slice: &[&'static [u8]]) -> Box<[GcRef<LuaString>]> {
        slice
            .iter()
            .map(|entry| state.gc.intern_string_static(entry))
            .collect()
    }
}
