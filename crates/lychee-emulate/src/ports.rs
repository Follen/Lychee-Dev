use std::collections::BTreeMap;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Provenance classification for every piece of data returned to Lua APIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DataProvenance {
    ClientDb2,
    ClientDerived,
    LiveProbeFact,
    SyntheticSeed,
    Unknown,
}

/// Explicit lookup result preventing missing tables or encrypted WDC rows from
/// silently masquerading as zero or NotFound.
#[derive(Debug, Clone, PartialEq)]
pub enum DataLookup<T> {
    Found {
        value: T,
        provenance: DataProvenance,
    },
    NotFound,
    EncryptedRow {
        table: &'static str,
        row_id: u32,
        key_id: Option<u64>,
    },
    Unavailable {
        reason: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceOrigin {
    Blizzard,
    Addon,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddonFileEntry {
    pub addon_name: String,
    pub rel_path: String,
}

/// Read-only source layer mounting Layer 0 (`.lycsrc` Blizzard UI) and Layer 1 (`--addon`).
pub trait SourceLayer: Send + Sync {
    fn read_file(&self, origin: SourceOrigin, rel_path: &str) -> Option<Arc<[u8]>>;
    fn resolve_case_insensitive(&self, origin: SourceOrigin, rel_path: &str) -> Option<String>;
    fn layer_digest(&self) -> String;
}

/// Compact runtime projection row for `C_Texture.GetAtlasInfo`.
#[derive(Debug, Clone, PartialEq)]
pub struct AtlasEntry {
    pub name: String,
    pub file: String,
    pub file_data_id: u32,
    pub width: u32,
    pub height: u32,
    pub left_tex_coord: f32,
    pub right_tex_coord: f32,
    pub top_tex_coord: f32,
    pub bottom_tex_coord: f32,
    pub tiles_horizontally: bool,
    pub tiles_vertically: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CVarMetaRecord {
    pub name: String,
    pub default_value: String,
    pub flags: u32,
    pub provenance: DataProvenance,
}

/// Narrow data query port implemented by local `lychee-data` projections or test fixtures.
pub trait DataProvider: Send + Sync {
    fn global_string(&self, key: &str) -> DataLookup<Arc<str>>;
    fn global_color(&self, tag: &str) -> DataLookup<u32>;
    fn all_global_colors(&self) -> DataLookup<Vec<(String, u32)>> {
        DataLookup::Unavailable {
            reason: "GlobalColor projection not attached".to_owned(),
        }
    }
    fn atlas_by_name(&self, name: &str) -> DataLookup<AtlasEntry>;
    fn spell_name(&self, spell_id: u32) -> DataLookup<Arc<str>>;
    fn spell_aura_secrecy_mask(&self, spell_id: u32) -> DataLookup<u32>;
    fn cvar_meta(&self, name: &str) -> DataLookup<CVarMetaRecord>;
}

/// Read-only Blizzard API metadata overlay (enums, constants, and known `C_*` namespaces)
/// extracted from a cached `.lycsrc` snapshot without executing Blizzard UI Lua.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiCatalogOverlay {
    pub enums: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
    pub constants: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
    pub namespaces: BTreeMap<String, Vec<String>>,
}

/// Empty offline data provider reporting `Unavailable` honestly (zero fabricated values).
#[derive(Debug, Default)]
pub struct NullDataProvider;

impl DataProvider for NullDataProvider {
    fn global_string(&self, _key: &str) -> DataLookup<Arc<str>> {
        DataLookup::Unavailable {
            reason: "GlobalStrings projection not attached".to_owned(),
        }
    }
    fn global_color(&self, _tag: &str) -> DataLookup<u32> {
        DataLookup::Unavailable {
            reason: "GlobalColor projection not attached".to_owned(),
        }
    }
    fn atlas_by_name(&self, _name: &str) -> DataLookup<AtlasEntry> {
        DataLookup::Unavailable {
            reason: "UiTextureAtlas projection not attached".to_owned(),
        }
    }
    fn spell_name(&self, _spell_id: u32) -> DataLookup<Arc<str>> {
        DataLookup::Unavailable {
            reason: "SpellName projection not attached".to_owned(),
        }
    }
    fn spell_aura_secrecy_mask(&self, _spell_id: u32) -> DataLookup<u32> {
        DataLookup::Unavailable {
            reason: "SpellMisc projection not attached".to_owned(),
        }
    }
    fn cvar_meta(&self, _name: &str) -> DataLookup<CVarMetaRecord> {
        DataLookup::Unavailable {
            reason: "CVar metadata catalog not attached".to_owned(),
        }
    }
}

/// Text measurement request shared between headless layout and DirectWrite rendering.
#[derive(Debug, Clone)]
pub struct TextMeasureRequest<'a> {
    pub text: &'a str,
    pub font_key: &'a str,
    pub font_height: f32,
    pub max_width: Option<f32>,
    pub word_wrap: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TextMetrics {
    pub width: f32,
    pub height: f32,
    pub line_count: u32,
    pub baseline: f32,
}

pub trait TextMeasurer: Send + Sync {
    fn measure(&self, req: &TextMeasureRequest<'_>) -> TextMetrics;
}

/// Deterministic fallback measurer for unit tests when DirectWrite is not attached.
#[derive(Debug, Default)]
pub struct FallbackTextMeasurer;

impl TextMeasurer for FallbackTextMeasurer {
    fn measure(&self, req: &TextMeasureRequest<'_>) -> TextMetrics {
        let char_w = (req.font_height * 0.55).max(1.0);
        let line_h = (req.font_height * 1.25).max(1.0);
        let mut lines = 1u32;
        let mut max_w = 0.0f32;
        for raw_line in req.text.split('\n') {
            let mut line_w = 0.0f32;
            for ch in raw_line.chars() {
                let advance = if ch.is_ascii() { char_w } else { req.font_height };
                if let Some(limit) = req.max_width
                    && req.word_wrap
                    && line_w > 0.0
                    && line_w + advance > limit
                {
                    max_w = max_w.max(line_w);
                    lines += 1;
                    line_w = advance;
                } else {
                    line_w += advance;
                }
            }
            max_w = max_w.max(line_w);
            lines += 1;
        }
        lines = lines.saturating_sub(1).max(1);
        TextMetrics {
            width: max_w,
            height: line_h * lines as f32,
            line_count: lines,
            baseline: req.font_height * 0.8,
        }
    }
}
