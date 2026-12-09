use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::PathBuf;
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

/// Explicit read/write permission policy for derived bytecode or AST caches.
/// `emulate run` MUST always pass `Disabled` or `ReadOnly` (zero disk writes).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum BytecodeCachePolicy {
    #[default]
    Disabled,
    ReadOnly(PathBuf),
    ReadWrite(PathBuf),
}

/// Explicit source read failure reason distinguishing missing files, case ambiguities, and path safety.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceReadError {
    NotFound,
    Ambiguous(Vec<String>),
    OutOfBounds(String),
    Io(String),
}

/// Read-only source layer mounting Layer 0 (`.lycsrc` Blizzard UI) and Layer 1 (`--addon`).
pub trait SourceLayer: Send + Sync {
    fn list_addon_dirs(&self, origin: SourceOrigin) -> Vec<String>;
    fn list_addon_tocs(&self, origin: SourceOrigin, addon_folder: &str) -> Vec<String>;
    fn read_file(&self, origin: SourceOrigin, rel_path: &str) -> Option<Arc<[u8]>>;
    fn resolve_case_insensitive(&self, origin: SourceOrigin, rel_path: &str) -> Option<String>;
    fn read_file_checked(
        &self,
        origin: SourceOrigin,
        rel_path: &str,
    ) -> Result<Arc<[u8]>, SourceReadError> {
        self.read_file(origin, rel_path)
            .ok_or(SourceReadError::NotFound)
    }
    fn layer_digest(&self) -> String;
    fn api_catalog(&self) -> Option<Arc<ApiCatalogOverlay>> {
        None
    }
}

/// 9-slice / 3-slice margin metadata for a DB2 atlas element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtlasSliceRecord {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
    pub tiled: bool,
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

/// Public item-related tooltip records available from an attached data projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemTooltipQuery {
    Item(u32),
    Toy(u32),
    Heirloom(u32),
    TradeSkill { recipe: u32, reagent: Option<u32> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ItemTooltipRecord {
    pub name: String,
    pub link: Option<String>,
    pub lines: Vec<(String, Option<String>)>,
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
    fn atlas_slice(&self, _name: &str) -> DataLookup<AtlasSliceRecord> {
        DataLookup::Unavailable {
            reason: "UiTextureAtlasElementSliceData projection not attached".to_owned(),
        }
    }
    fn item_tooltip(&self, _query: ItemTooltipQuery) -> DataLookup<ItemTooltipRecord> {
        DataLookup::Unavailable {
            reason: "item tooltip projection not attached".to_owned(),
        }
    }
    fn spell_name(&self, spell_id: u32) -> DataLookup<Arc<str>>;
    fn spell_aura_secrecy_mask(&self, spell_id: u32) -> DataLookup<u32>;
    fn quest_ui_map(&self, _quest_id: u32) -> DataLookup<u32> {
        DataLookup::Unavailable {
            reason: "QuestPOIBlob projection not attached".to_owned(),
        }
    }
    fn cvar_meta(&self, name: &str) -> DataLookup<CVarMetaRecord>;
}

/// Narrow locale formatting / collation port backed by `System32\icu.dll` on Windows.
pub trait IntlProvider: Send + Sync {
    fn format_number(&self, locale: &str, value: f64) -> Option<String>;
    fn format_percent(&self, locale: &str, value: f64) -> Option<String>;
    fn compare_collation(&self, locale: &str, a: &str, b: &str) -> Option<Ordering>;
}

#[derive(Debug, Default)]
pub struct FallbackIntlProvider;

impl IntlProvider for FallbackIntlProvider {
    fn format_number(&self, _locale: &str, value: f64) -> Option<String> {
        if value.fract() == 0.0 && value.abs() < 1e15 {
            Some(format!("{}", value as i64))
        } else {
            Some(format!("{value:.2}"))
        }
    }

    fn format_percent(&self, _locale: &str, value: f64) -> Option<String> {
        Some(format!("{:.0}%", value * 100.0))
    }

    fn compare_collation(&self, _locale: &str, a: &str, b: &str) -> Option<Ordering> {
        Some(a.cmp(b))
    }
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

/// Text measurement port used exclusively on the single-threaded `EmulateSession` thread.
/// Intentionally does not require `Send + Sync` so DirectWrite COM objects stay on their owning thread.
pub trait TextMeasurer {
    fn measure(&self, req: &TextMeasureRequest<'_>) -> TextMetrics;
    /// Position within the laid-out string at a UTF-8 boundary, relative to its origin.
    fn caret(&self, req: &TextMeasureRequest<'_>, byte: usize) -> crate::UiRect {
        let mut start = 0;
        let mut y = 0.;
        let line_height = self
            .measure(&TextMeasureRequest {
                text: "M",
                word_wrap: false,
                ..req.clone()
            })
            .height;
        for (offset, ch) in req
            .text
            .char_indices()
            .take_while(|(offset, _)| *offset < byte)
        {
            let end = offset + ch.len_utf8();
            if ch == '\n' {
                start = end;
                y += line_height;
            } else if req.word_wrap
                && offset > start
                && req.max_width.is_some_and(|width| {
                    self.measure(&TextMeasureRequest {
                        text: &req.text[start..end],
                        word_wrap: false,
                        ..req.clone()
                    })
                    .width
                        > width
                })
            {
                start = offset;
                y += line_height;
            }
        }
        let x = self
            .measure(&TextMeasureRequest {
                text: req.text.get(start..byte).unwrap_or(""),
                word_wrap: false,
                ..req.clone()
            })
            .width;
        crate::UiRect::new(x, y, 1., line_height)
    }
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
                let advance = if ch.is_ascii() {
                    char_w
                } else {
                    req.font_height
                };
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
