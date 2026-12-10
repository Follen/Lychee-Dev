// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/state_types/social, GPL-3.0-only).
#[derive(Debug, Clone)]
pub struct BnetFriend {
    /// 1-based index in the friends list (display order).
    pub friend_index: i32,
    /// Unique GUID for the BNet account (format: "BNet-0-<id>").
    pub bnet_account_guid: String,
    /// Numeric BNet account id (maps to `bnetAccountID` in the retail struct).
    pub bnet_account_id: i32,
    /// BattleTag display name (e.g. "Thrall#1234").
    pub battle_tag: String,
    /// Account name shown in the BNet friends list.
    pub account_name: String,
    /// Custom note set on this friend.
    pub note: String,
    /// Best-effort 12.1 title-friend custom display name.
    pub custom_title_friend_name: Option<String>,
    /// Best-effort 12.1 title-friend tags, exposed as `friendTags`.
    pub friend_tags: Vec<String>,
    /// Custom away message ("customMessage" in the retail struct).
    pub custom_message: String,
    /// Timestamp of the custom message (0 when not set).
    pub custom_message_time: i32,
    /// Whether this friend appears offline intentionally.
    pub appear_offline: bool,
    /// Whether this is a BattleTag friend (vs. RealID).
    pub is_battle_tag_friend: bool,
    /// `Enum.BattleNetFriendLevel` (1 BattleTag, 2 RealID, 3 Title).
    pub friend_level: i32,
    /// Whether this entry represents a real friend vs. a pending request.
    pub is_friend: bool,
    /// Whether the friend is marked as a favorite.
    pub is_favorite: bool,
    /// Whether the friend has AFK status set.
    pub is_afk: bool,
    /// Whether the friend has DND status set.
    pub is_dnd: bool,
    /// Last-online timestamp (0 when currently online or unknown).
    pub last_online_time: i32,
    /// RAF link type (0 = none).
    pub raf_link_type: i32,
    /// Nested game-account list (one per Blizzard game logged in).
    pub game_accounts: Vec<BnetGameAccount>,
}
#[derive(Debug, Clone)]
pub struct BnetGameAccount {
    /// Unique GUID for this WoW/game account (format: "Player-<realm>-<id>").
    pub wow_account_guid: String,
    /// Numeric game account id (maps to `gameAccountID` in the retail struct).
    pub game_account_id: i32,
    /// Character name, or empty string when not in WoW.
    pub character_name: String,
    /// Explicit Forever surname, separate from first name and realm.
    pub surname: String,
    pub name_separator: CharacterNameSeparator,
    /// Realm name as shown in the UI.
    pub realm_name: String,
    /// Realm display name (may differ from `realm_name` in cross-realm contexts).
    pub realm_display_name: String,
    /// Numeric realm id.
    pub realm_id: i32,
    /// Character class id (1=Warrior … 13=Evoker); 0 when not applicable.
    pub class_id: i32,
    /// Class name string (e.g. "Paladin").
    pub class_name: String,
    /// Character level; 0 when not in WoW.
    pub character_level: i32,
    /// Current zone name.
    pub area_name: String,
    /// Whether this account is currently online.
    pub is_online: bool,
    /// Whether the game client is currently AFK.
    pub is_game_afk: bool,
    /// Whether the game client has DND set.
    pub is_game_busy: bool,
    /// Blizzard client program identifier (e.g. "WoW", "D3", "S2").
    pub client_program: String,
    /// Faction string: "Alliance", "Horde", or "" for neutral/non-WoW.
    pub faction_name: String,
    /// Race name string (e.g. "Human").
    pub race_name: String,
    /// Rich-presence text (game/activity description).
    pub rich_presence: String,
    /// Whether the player can be summoned.
    pub can_summon: bool,
    /// Whether this account is in the current region.
    pub is_in_current_region: bool,
    /// Whether this account has game focus.
    pub has_focus: bool,
    /// WoW project id (e.g. 1 for retail, 2 for classic).
    pub wow_project_id: i32,
    /// Timerunning season id (0 when not in a timerunning season).
    pub timerunning_season_id: i32,
    /// Numeric region id.
    pub region_id: i32,
    /// Player GUID string (character GUID, distinct from bnet/game account GUIDs).
    pub player_guid: String,
}
#[derive(Debug, Clone)]
pub struct BnetFriendInvite {
    pub invite_id: i32,
    pub battle_tag: String,
    pub account_name: String,
    pub friend_level: i32,
    pub creation_timestamp: i64,
}
#[derive(Debug, Clone)]
pub enum CharacterNameSeparator {
    Space,
    Hyphen,
}
#[derive(Debug, Clone)]
pub struct BnetBlockedEntry {
    pub blocked_id: i32,
    pub name: String,
}
#[derive(Debug, Clone, Default)]
pub struct PlayerBattleNetInfo {
    pub battle_tag: Option<String>,
    pub account_id: i32,
    pub broadcast_text: String,
    pub is_afk: bool,
    pub is_dnd: bool,
    pub is_real_id_enabled: bool,
    pub is_appear_offline: bool,
}
#[derive(Debug, Clone)]
pub struct BattleNetConnectionState {
    /// INFERRED: false represents the native excluded connection mode.
    pub features_enabled: bool,
    /// INFERRED host-supplied connection/service availability.
    pub connected: bool,
}
impl Default for BattleNetConnectionState {
    fn default() -> Self {
        Self {
            features_enabled: true,
            connected: false,
        }
    }
}

#[derive(Debug, Default)]
pub struct BattleNet {
    pub supported_friend_tags: std::collections::BTreeSet<u32>,
    pub friends: Vec<BnetFriend>,
    pub invites: Vec<BnetFriendInvite>,
    pub account: PlayerBattleNetInfo,
    pub account_present: bool,
    pub connection: BattleNetConnectionState,
    pub selected: Option<i32>,
    pub outgoing: Vec<(String, String)>,
    pub title_requests: Vec<String>,
    pub invited_game_account: Option<i32>,
    pub blocks: Vec<BnetBlockedEntry>,
    pub selected_block: Option<i32>,
    pub features: AccountFeatures,
}

#[derive(Debug)]
pub struct AccountFeatures {
    pub friend_tags: bool,
    pub title_friend_custom_names: bool,
    pub title_friends: bool,
    pub friends_list_enabled: bool,
    pub friends_list_supported: bool,
}
impl Default for AccountFeatures {
    fn default() -> Self {
        Self {
            friend_tags: true,
            title_friend_custom_names: true,
            title_friends: true,
            friends_list_enabled: true,
            friends_list_supported: true,
        }
    }
}
