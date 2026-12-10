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
        let mut units = BTreeMap::new();
        units.insert(
            "player".to_owned(),
            UnitRecord {
                guid: "Player-0000-00000001".to_owned(),
                name: "LycheeTester".to_owned(),
                class_file: "MAGE".to_owned(),
                level: 80,
                health: 100,
                max_health: 100,
                power: 100,
                max_power: 100,
                power_type: 0,
            },
        );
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
    pub fn deterministic_hash(&self) -> String {
        let bytes = serde_json::to_vec(self).unwrap_or_default();
        blake3::hash(&bytes).to_hex().to_string()
    }
}

/// Typed `A_Admin` / CLI `apply` / Workbench panel transaction action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AdminAction {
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
