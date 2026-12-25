use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::input::HostInputEvent;
use crate::ports::DataProvenance;

fn default_synthetic_provenance() -> DataProvenance {
    DataProvenance::SyntheticSeed
}

/// Deterministic API stub rule installed via `AdminAction::StubApi`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ApiStubRule {
    #[serde(default)]
    pub returns: Vec<serde_json::Value>,
    #[serde(default)]
    pub sequence: Vec<Vec<serde_json::Value>>,
    #[serde(default)]
    pub match_args: Option<Vec<serde_json::Value>>,
    #[serde(default = "default_synthetic_provenance")]
    pub provenance: DataProvenance,
    #[serde(default)]
    pub call_count: u64,
}

/// Deterministic virtual microsecond clock; wall-clock time never enters simulation logic.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ManualClock {
    pub now_us: u64,
    pub frame_step_us: u64,
}

impl ManualClock {
    pub const DEFAULT_FRAME_STEP_US: u64 = 16_667;

    pub const fn new() -> Self {
        Self {
            now_us: 0,
            frame_step_us: Self::DEFAULT_FRAME_STEP_US,
        }
    }

    pub fn advance_us(&mut self, delta_us: u64) -> u64 {
        self.now_us = self.now_us.saturating_add(delta_us);
        self.now_us
    }

    pub fn seconds(&self) -> f64 {
        self.now_us as f64 / 1_000_000.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UnitRecord {
    pub guid: String,
    pub name: String,
    pub class_file: String,
    pub level: i32,
    pub health: i64,
    pub max_health: i64,
    pub power: i64,
    pub max_power: i64,
    pub power_type: u8,
}

impl UnitRecord {
    fn player() -> Self {
        Self {
            guid: "Player-0000-00000001".into(),
            name: "LycheeTester".into(),
            class_file: "MAGE".into(),
            level: 80,
            health: 100,
            max_health: 100,
            power: 100,
            max_power: 100,
            power_type: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AuraRecord {
    pub aura_instance_id: u64,
    pub spell_id: u32,
    pub name: String,
    pub applications: u32,
    pub duration_sec: f64,
    pub expiration_time_sec: f64,
    pub is_helpful: bool,
    pub secret_fields: Vec<String>,
}

/// Serializable, deterministic simulated world state owned exclusively by `EmulateSession`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorldState {
    pub in_combat: bool,
    pub target_guid: Option<String>,
    pub zone_name: String,
    pub subzone_name: String,
    pub units: BTreeMap<String, UnitRecord>,
    pub auras: BTreeMap<String, Vec<AuraRecord>>,
    pub cvars: BTreeMap<String, String>,
    pub next_aura_instance_id: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub api_stubs: BTreeMap<String, Vec<ApiStubRule>>,
}

impl Default for WorldState {
    fn default() -> Self {
        let units = BTreeMap::from([("player".to_owned(), UnitRecord::player())]);
        let mut cvars = BTreeMap::new();
        cvars.insert("uiScale".to_owned(), "1.0".to_owned());
        cvars.insert("useUiScale".to_owned(), "1".to_owned());
        cvars.insert("textLocale".to_owned(), "zhCN".to_owned());
        Self {
            in_combat: false,
            target_guid: None,
            zone_name: "Dornogal".to_owned(),
            subzone_name: "Foundation Hall".to_owned(),
            units,
            auras: BTreeMap::new(),
            cvars,
            next_aura_instance_id: 1,
            api_stubs: BTreeMap::new(),
        }
    }
}

impl WorldState {
    pub(crate) fn tick_demo_unit(&mut self, unit: &str, phase: i64, now: f64) -> (String, String) {
        let player = unit == "player";
        let record = self.units.entry(unit.into()).or_insert_with(|| {
            if player {
                UnitRecord::player()
            } else {
                UnitRecord {
                    guid: "Creature-0000-00000002".into(),
                    name: "Training Dummy".into(),
                    class_file: "WARRIOR".into(),
                    ..UnitRecord::player()
                }
            }
        });
        let scaled = |max: i64, percent: i64| (i128::from(max) * i128::from(percent) / 100) as i64;
        if record.max_health <= 0 {
            record.max_health = 100;
        }
        if record.max_power <= 0 {
            record.max_power = 100;
        }
        record.health = scaled(record.max_health, 20 + phase * 5);
        record.power_type = 0;
        record.power = scaled(record.max_power, 100 - phase * 5);

        let (spell_id, name) = if player {
            (1459, "Arcane Intellect")
        } else {
            (12654, "Ignite")
        };
        let auras = self.auras.entry(unit.into()).or_default();
        if let Some(aura) = auras
            .iter_mut()
            .find(|a| a.spell_id == spell_id && a.is_helpful == player)
        {
            aura.duration_sec = 8.;
            aura.expiration_time_sec = now + aura.duration_sec;
        } else {
            let id = self.next_aura_instance_id;
            self.next_aura_instance_id += 1;
            auras.push(AuraRecord {
                aura_instance_id: id,
                spell_id,
                name: name.into(),
                applications: 1,
                duration_sec: 8.,
                expiration_time_sec: now + 8.,
                is_helpful: player,
                secret_fields: Vec::new(),
            });
        }
        (record.guid.clone(), record.name.clone())
    }

    pub fn deterministic_hash(&self) -> String {
        let bytes = serde_json::to_vec(self).unwrap_or_default();
        blake3::hash(&bytes).to_hex().to_string()
    }
}

fn default_player() -> String {
    "player".into()
}
fn default_target() -> String {
    "target".into()
}
fn default_party() -> String {
    "PARTY".into()
}
fn default_level() -> i32 {
    80
}
fn default_hp() -> i64 {
    100
}
fn default_true() -> bool {
    true
}

/// One member of the complete party or raid roster supplied by the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GroupMemberSpec {
    pub unit: String,
    pub name: String,
    pub class_file: String,
    #[serde(default = "default_level")]
    pub level: i32,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default = "default_true")]
    pub online: bool,
    #[serde(default)]
    pub health: Option<i64>,
    #[serde(default)]
    pub max_health: Option<i64>,
}

/// Typed `A_Admin` / CLI `apply` / Workbench panel transaction action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AdminAction {
    SetUnitIdentity {
        unit: String,
        name: String,
        class_file: String,
        level: i32,
        #[serde(default)]
        guid: Option<String>,
        #[serde(default)]
        race_index: Option<usize>,
        #[serde(default)]
        sex: Option<u8>,
        #[serde(default)]
        effective_level: Option<i32>,
    },
    RemoveUnit {
        unit: String,
    },
    SetUnitStatus {
        unit: String,
        #[serde(default)]
        dead: Option<bool>,
        #[serde(default)]
        ghost: Option<bool>,
        #[serde(default)]
        afk: Option<bool>,
        #[serde(default)]
        dnd: Option<bool>,
        #[serde(default)]
        connected: Option<bool>,
        #[serde(default)]
        resting: Option<bool>,
        #[serde(default)]
        in_range: Option<bool>,
    },
    SetUnitThreat {
        unit: String,
        target: String,
        status: u8,
        #[serde(default)]
        scaled_pct: f64,
        #[serde(default)]
        raw_pct: f64,
        #[serde(default)]
        threat_value: i64,
    },
    RemoveAura {
        unit: String,
        #[serde(default)]
        aura_instance_id: Option<u64>,
        #[serde(default)]
        spell_id: Option<u32>,
    },
    ClearAuras {
        unit: String,
    },
    SetSpecialization {
        spec_index: u32,
    },
    StartCast {
        #[serde(default = "default_player")]
        unit: String,
        spell_id: u32,
        name: String,
        duration_sec: f64,
        #[serde(default)]
        icon: String,
        #[serde(default)]
        is_channel: bool,
        #[serde(default)]
        empower_stages: u32,
    },
    StopCast {
        #[serde(default = "default_player")]
        unit: String,
        #[serde(default)]
        interrupted: bool,
        #[serde(default)]
        is_channel: bool,
    },
    SetSpellOverlay {
        spell_id: u32,
        active: bool,
    },
    SetComboPoints {
        #[serde(default = "default_player")]
        unit: String,
        #[serde(default = "default_target")]
        target: String,
        points: u32,
    },
    SetStagger {
        amount: f64,
    },
    SetTotem {
        slot: usize,
        name: String,
        spell_id: u32,
        duration_sec: f64,
        #[serde(default)]
        icon: u32,
    },
    SetActionSlot {
        slot: u32,
        action_type: String,
        id: u32,
        #[serde(default)]
        sub_type: Option<String>,
    },
    SetCooldownViewer {
        cooldown_id: i32,
        spell_id: u32,
        #[serde(default)]
        category: i32,
        #[serde(default)]
        charges: u32,
    },
    SetGroup {
        is_raid: bool,
        #[serde(default)]
        leader: Option<String>,
        members: Vec<GroupMemberSpec>,
    },
    SetRaidTarget {
        unit: String,
        #[serde(default)]
        marker: Option<u8>,
    },
    SetEncounter {
        active: bool,
        #[serde(default)]
        encounter_id: u32,
        #[serde(default)]
        encounter_name: String,
        #[serde(default)]
        difficulty_id: u32,
        #[serde(default)]
        group_size: u32,
        #[serde(default)]
        success: bool,
    },
    SetChallengeMode {
        active: bool,
        #[serde(default)]
        map_id: u32,
        #[serde(default)]
        level: u32,
    },
    SetInstance {
        name: String,
        instance_type: String,
        difficulty_id: u32,
        map_id: u32,
        #[serde(default)]
        max_players: u32,
    },
    SetZone {
        zone_name: String,
        #[serde(default)]
        subzone_name: Option<String>,
        #[serde(default)]
        map_id: Option<u32>,
        #[serde(default)]
        x: Option<f64>,
        #[serde(default)]
        y: Option<f64>,
        #[serde(default)]
        pvp_territory: Option<String>,
    },
    SpawnNameplate {
        unit: String,
        name: String,
        #[serde(default)]
        guid: Option<String>,
        #[serde(default)]
        class_file: Option<String>,
        #[serde(default = "default_level")]
        level: i32,
        #[serde(default = "default_hp")]
        health: i64,
        #[serde(default = "default_hp")]
        max_health: i64,
    },
    RemoveNameplate {
        unit: String,
    },
    SetMoney {
        copper: u64,
    },
    SetBagSlot {
        bag: i32,
        slot: usize,
        #[serde(default)]
        item_id: Option<u32>,
        #[serde(default)]
        count: u32,
        #[serde(default)]
        item_link: Option<String>,
        #[serde(default)]
        quality: Option<u32>,
    },
    SetEquipmentSlot {
        #[serde(default = "default_player")]
        unit: String,
        slot: u32,
        #[serde(default)]
        item_id: Option<u32>,
        #[serde(default)]
        item_link: Option<String>,
        #[serde(default)]
        quality: Option<u32>,
        #[serde(default)]
        durability: Option<(u32, u32)>,
    },
    SetCurrency {
        currency_id: u32,
        quantity: i32,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        max_quantity: Option<i32>,
    },
    SetMerchant {
        open: bool,
        #[serde(default)]
        items: Vec<serde_json::Value>,
    },
    AddOwnedAuction {
        auction_id: u32,
        item_id: u32,
        quantity: u32,
        buyout_amount: u64,
        #[serde(default)]
        status: u32,
    },
    AddMailMessage {
        sender: String,
        subject: String,
        #[serde(default)]
        body: String,
        #[serde(default)]
        money: u64,
        #[serde(default)]
        days_left: f64,
    },
    ReceiveChatMessage {
        event: String,
        message: String,
        sender: String,
        #[serde(default)]
        language: String,
        #[serde(default)]
        channel_name: String,
    },
    ReceiveAddonMessage {
        prefix: String,
        message: String,
        #[serde(default = "default_party")]
        distribution: String,
        #[serde(default)]
        sender: String,
    },
    SetLossOfControl {
        #[serde(default = "default_player")]
        unit: String,
        loc_type: String,
        spell_id: u32,
        display_text: String,
        duration_sec: f64,
        #[serde(default)]
        icon_texture: u32,
        #[serde(default)]
        priority: u32,
    },
    ClearLossOfControl {
        #[serde(default = "default_player")]
        unit: String,
    },
    SetSecrecy {
        #[serde(default)]
        stats: Option<bool>,
        #[serde(default)]
        cooldowns: Option<bool>,
        #[serde(default)]
        auras: Option<bool>,
        #[serde(default)]
        hide_unit_guid: Option<String>,
        #[serde(default)]
        own_unit_guid: Option<String>,
    },
    SetGameRule {
        name: String,
        #[serde(default)]
        integer: i64,
        #[serde(default)]
        number: f64,
        #[serde(default)]
        text: String,
    },
    SetUnitHealth {
        unit: String,
        current: i64,
        max: i64,
    },
    SetUnitPower {
        unit: String,
        power_type: u8,
        current: i64,
        max: i64,
    },
    SetCombat {
        in_combat: bool,
    },
    CombatLogEvent {
        subevent: String,
        source_guid: String,
        source_name: String,
        dest_guid: String,
        dest_name: String,
        #[serde(default)]
        spell_id: u32,
        #[serde(default)]
        spell_name: String,
        #[serde(default)]
        amount: i64,
        #[serde(default)]
        critical: bool,
    },
    SimulateCombatTick {
        #[serde(default)]
        step: u32,
    },
    SetTarget {
        unit_guid: Option<String>,
    },
    ApplyAura {
        unit: String,
        spell_id: u32,
        name: String,
        applications: u32,
        duration_sec: f64,
        is_helpful: bool,
        #[serde(default)]
        secret_fields: Vec<String>,
    },
    StepClock {
        delta_us: u64,
    },
    StepFrames {
        frames: u32,
    },
    DispatchInput {
        input: HostInputEvent,
    },
    FireEvent {
        name: String,
        #[serde(default)]
        args: Vec<serde_json::Value>,
    },
    Slash {
        command: String,
        #[serde(default)]
        args: String,
    },
    EvalAddonLua {
        code: String,
    },
    SetCVar {
        name: String,
        value: String,
    },
    StubApi {
        api: String,
        #[serde(default)]
        returns: Vec<serde_json::Value>,
        #[serde(default)]
        sequence: Vec<Vec<serde_json::Value>>,
        #[serde(default)]
        match_args: Option<Vec<serde_json::Value>>,
        #[serde(default = "default_synthetic_provenance")]
        provenance: DataProvenance,
    },
    ClearApiStub {
        #[serde(default)]
        api: Option<String>,
    },
}

impl AdminAction {
    /// Returns the snake-case `op` discriminator name for diagnostics.
    pub const fn op_name(&self) -> &'static str {
        use AdminAction::*;
        match self {
            SetUnitIdentity { .. } => "set_unit_identity",
            RemoveUnit { .. } => "remove_unit",
            SetUnitStatus { .. } => "set_unit_status",
            SetUnitThreat { .. } => "set_unit_threat",
            RemoveAura { .. } => "remove_aura",
            ClearAuras { .. } => "clear_auras",
            SetSpecialization { .. } => "set_specialization",
            StartCast { .. } => "start_cast",
            StopCast { .. } => "stop_cast",
            SetSpellOverlay { .. } => "set_spell_overlay",
            SetComboPoints { .. } => "set_combo_points",
            SetStagger { .. } => "set_stagger",
            SetTotem { .. } => "set_totem",
            SetActionSlot { .. } => "set_action_slot",
            SetCooldownViewer { .. } => "set_cooldown_viewer",
            SetGroup { .. } => "set_group",
            SetRaidTarget { .. } => "set_raid_target",
            SetEncounter { .. } => "set_encounter",
            SetChallengeMode { .. } => "set_challenge_mode",
            SetInstance { .. } => "set_instance",
            SetZone { .. } => "set_zone",
            SpawnNameplate { .. } => "spawn_nameplate",
            RemoveNameplate { .. } => "remove_nameplate",
            SetMoney { .. } => "set_money",
            SetBagSlot { .. } => "set_bag_slot",
            SetEquipmentSlot { .. } => "set_equipment_slot",
            SetCurrency { .. } => "set_currency",
            SetMerchant { .. } => "set_merchant",
            AddOwnedAuction { .. } => "add_owned_auction",
            AddMailMessage { .. } => "add_mail_message",
            ReceiveChatMessage { .. } => "receive_chat_message",
            ReceiveAddonMessage { .. } => "receive_addon_message",
            SetLossOfControl { .. } => "set_loss_of_control",
            ClearLossOfControl { .. } => "clear_loss_of_control",
            SetSecrecy { .. } => "set_secrecy",
            SetGameRule { .. } => "set_game_rule",
            SetUnitHealth { .. } => "set_unit_health",
            SetUnitPower { .. } => "set_unit_power",
            SetCombat { .. } => "set_combat",
            CombatLogEvent { .. } => "combat_log_event",
            SimulateCombatTick { .. } => "simulate_combat_tick",
            SetTarget { .. } => "set_target",
            ApplyAura { .. } => "apply_aura",
            StepClock { .. } => "step_clock",
            StepFrames { .. } => "step_frames",
            DispatchInput { .. } => "dispatch_input",
            FireEvent { .. } => "fire_event",
            Slash { .. } => "slash",
            EvalAddonLua { .. } => "eval_addon_lua",
            SetCVar { .. } => "set_c_var",
            StubApi { .. } => "stub_api",
            ClearApiStub { .. } => "clear_api_stub",
        }
    }

    /// Whether this action establishes persistent world state and may run before
    /// Blizzard UI and addons load (`ActionPlan.initial`).
    pub const fn is_initial_eligible(&self) -> bool {
        !matches!(
            self,
            Self::CombatLogEvent { .. }
                | Self::SimulateCombatTick { .. }
                | Self::ReceiveChatMessage { .. }
                | Self::ReceiveAddonMessage { .. }
                | Self::StepClock { .. }
                | Self::StepFrames { .. }
                | Self::DispatchInput { .. }
                | Self::FireEvent { .. }
                | Self::Slash { .. }
                | Self::EvalAddonLua { .. }
        )
    }
}

/// Unified scenario plan accepted by `--actions-json` and `--actions-file`.
///
/// Accepts either the structured `{ "initial": [...], "actions": [...] }` envelope
/// or a bare JSON array `[...]` (interpreted as runtime `actions`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActionPlan {
    #[serde(default)]
    pub initial: Vec<AdminAction>,
    #[serde(default)]
    pub actions: Vec<AdminAction>,
}

impl ActionPlan {
    pub fn parse_json(raw: &str) -> Result<Self, serde_json::Error> {
        let value: serde_json::Value = serde_json::from_str(raw)?;
        if value.is_array() {
            let actions: Vec<AdminAction> = serde_json::from_value(value)?;
            Ok(Self {
                initial: Vec::new(),
                actions,
            })
        } else {
            serde_json::from_value(value)
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        for (idx, action) in self.initial.iter().enumerate() {
            if !action.is_initial_eligible() {
                return Err(format!(
                    "initial[{idx}] action `{}` is runtime-only and cannot run before addon load; move it to `actions`",
                    action.op_name()
                ));
            }
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.initial.is_empty() && self.actions.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CoverageSummary {
    pub emulated_apis_called: u64,
    pub unsupported_apis: Vec<String>,
    #[serde(default)]
    pub documented_api_gaps: Vec<String>,
    pub encrypted_gaps: Vec<String>,
    pub unsupported_3d_frames: usize,
    pub security_violations: Vec<String>,
}
