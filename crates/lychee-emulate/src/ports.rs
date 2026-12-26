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

impl<T> DataLookup<T> {
    /// Project a found row while preserving gaps from the original lookup.
    pub fn and_then<U>(self, project: impl FnOnce(T) -> Option<U>, field: &str) -> DataLookup<U> {
        match self {
            Self::Found { value, provenance } => match project(value) {
                Some(value) => DataLookup::Found { value, provenance },
                None => DataLookup::Unavailable {
                    reason: format!("{field} unavailable"),
                },
            },
            Self::NotFound => DataLookup::NotFound,
            Self::EncryptedRow {
                table,
                row_id,
                key_id,
            } => DataLookup::EncryptedRow {
                table,
                row_id,
                key_id,
            },
            Self::Unavailable { reason } => DataLookup::Unavailable { reason },
        }
    }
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
    fn refreshed(&self) -> Result<Option<Arc<dyn SourceLayer>>, String> {
        Ok(None)
    }
    fn addon_roots(&self) -> BTreeMap<String, PathBuf> {
        BTreeMap::new()
    }
    fn list_addon_dirs(&self, origin: SourceOrigin) -> Vec<String>;
    fn list_addon_tocs(&self, origin: SourceOrigin, addon_folder: &str) -> Vec<String>;
    fn read_file(&self, origin: SourceOrigin, rel_path: &str) -> Option<Arc<[u8]>>;
    fn resolve_case_insensitive(&self, origin: SourceOrigin, rel_path: &str) -> Option<String>;
    fn contains_loose_file(&self, path: &str) -> bool {
        self.resolve_case_insensitive(SourceOrigin::Addon, path)
            .is_some()
    }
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
    /// Return a fresh provider instance at UI-reload generation boundaries so
    /// hotfix or build updates never serve stale in-memory `OnceLock` projections.
    fn refresh_for_reload(&self) -> Option<Arc<dyn DataProvider>> {
        None
    }
    fn asset_file_id(&self, _path: &str) -> Option<u32> {
        None
    }
    fn has_asset_file_id(&self, _id: u32) -> bool {
        false
    }
    fn global_string(&self, key: &str) -> DataLookup<Arc<str>>;
    fn encounter_journal(&self) -> DataLookup<Arc<lychee_core::emulate::journal::Catalog>> {
        DataLookup::Unavailable {
            reason: "Journal records unavailable".into(),
        }
    }
    fn map_difficulties(&self, _map_id: u32) -> DataLookup<Vec<i32>> {
        DataLookup::Unavailable {
            reason: "MapDifficulty projection unavailable".into(),
        }
    }
    fn pet_abilities(&self) -> DataLookup<Arc<lychee_core::emulate::PetAbilityCatalog>> {
        DataLookup::Unavailable {
            reason: "BattlePetAbility projection unavailable".into(),
        }
    }
    fn specializations(&self) -> DataLookup<Arc<[lychee_core::emulate::SpecializationRecord]>> {
        DataLookup::Unavailable {
            reason: "ChrSpecialization projection unavailable".into(),
        }
    }
    fn localized_classes(
        &self,
        _female: bool,
    ) -> DataLookup<std::collections::BTreeMap<String, String>> {
        DataLookup::Unavailable {
            reason: "ChrClasses not attached".into(),
        }
    }
    fn all_global_strings(&self) -> DataLookup<Vec<(String, Arc<str>)>> {
        DataLookup::Unavailable {
            reason: "GlobalStrings projection not attached".into(),
        }
    }
    fn currency_definition(&self, _id: u32) -> DataLookup<serde_json::Value> {
        DataLookup::Unavailable {
            reason: "CurrencyTypes not attached".into(),
        }
    }
    fn map_fog_id(&self, _map: u32) -> DataLookup<u32> {
        DataLookup::Unavailable {
            reason: "UiMapFogOfWar not attached".into(),
        }
    }
    fn fog_info(&self, _id: u32) -> DataLookup<lychee_core::emulate::FogOfWarInfo> {
        DataLookup::Unavailable {
            reason: "UiMapFogOfWarVisualization not attached".into(),
        }
    }
    fn trait_tree_system(&self, _tree_id: u32) -> DataLookup<u32> {
        DataLookup::Unavailable {
            reason: "TraitTree projection not attached".into(),
        }
    }
    fn class_color(&self, _class: &str) -> DataLookup<[u8; 3]> {
        DataLookup::Unavailable {
            reason: "ChrClasses RGB fields unavailable".into(),
        }
    }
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
    fn scripted_animation_effects(&self) -> DataLookup<serde_json::Value> {
        DataLookup::Unavailable {
            reason: "UIScriptedAnimationEffect projection not attached".into(),
        }
    }
    fn item_icon(&self, _id: u32) -> DataLookup<u32> {
        DataLookup::Unavailable {
            reason: "Item projection not attached".into(),
        }
    }
    fn spell_icon(&self, _spell_id: u32) -> DataLookup<u32> {
        DataLookup::Unavailable {
            reason: "SpellMisc projection unavailable".into(),
        }
    }
    fn quest_exists(&self, _id: u32) -> DataLookup<()> {
        DataLookup::Unavailable {
            reason: "QuestV2 projection unavailable".into(),
        }
    }
    fn spell_name(&self, spell_id: u32) -> DataLookup<Arc<str>>;
    fn spell_aura_secrecy_mask(&self, spell_id: u32) -> DataLookup<u32>;
    fn instant_item(&self, _id: u32) -> DataLookup<lychee_core::emulate::InstantItemRecord> {
        DataLookup::Unavailable {
            reason: "Item and ItemClass projections unavailable".into(),
        }
    }
    fn item_vendor_value(&self, _id: u32) -> DataLookup<(u32, u64)> {
        DataLookup::Unavailable {
            reason: "ItemSparse vendor fields unavailable".into(),
        }
    }
    fn model_scene(&self, _id: u32) -> DataLookup<lychee_core::emulate::ModelSceneRecord> {
        DataLookup::Unavailable {
            reason: "UiModelScene projection unavailable".into(),
        }
    }
    fn map_art_id(&self, _id: u32) -> DataLookup<u32> {
        DataLookup::Unavailable {
            reason: "UiMapXMapArt unavailable".into(),
        }
    }
    fn map_art_layers(&self, _art_id: u32) -> DataLookup<serde_json::Value> {
        DataLookup::Unavailable {
            reason: "UiMapArtStyleLayer unavailable".into(),
        }
    }
    fn item_use_spell(&self, _id: u32) -> DataLookup<u32> {
        DataLookup::Unavailable {
            reason: "ItemEffect unavailable".into(),
        }
    }
    /// Direct children of a UiMap row, in map ID order.
    fn map_children(&self, _id: u32) -> Vec<u32> {
        Vec::new()
    }
    fn map_info(&self, _map_id: u32) -> DataLookup<serde_json::Value> {
        DataLookup::Unavailable {
            reason: "UiMap not attached".into(),
        }
    }
    fn quest_ui_map(&self, _quest_id: u32) -> DataLookup<u32> {
        DataLookup::Unavailable {
            reason: "QuestPOIBlob projection not attached".to_owned(),
        }
    }
    fn cvar_meta(&self, name: &str) -> DataLookup<CVarMetaRecord>;
}

#[derive(Clone, Copy, Debug)]
pub enum Unit {
    Second,
    Minute,
    Hour,
    Day,
}
#[derive(Clone, Copy, Debug)]
pub struct DurationPart {
    pub unit: Unit,
    pub value: f64,
    pub fraction_digits: u8,
}
#[repr(i32)]
#[derive(Clone, Copy, Debug)]
pub enum Width {
    Wide,
    Short,
    Narrow,
}
#[derive(Clone, Copy, Debug)]
pub enum Whitespace {
    Keep,
    Locale,
    Strip,
}

/// Narrow locale formatting / collation port backed by `System32\icu.dll` on Windows.
pub trait IntlProvider: Send + Sync {
    fn format_number(&self, locale: &str, value: f64) -> Option<String>;
    fn format_percent(&self, locale: &str, value: f64) -> Option<String>;
    fn format_duration_units(
        &self,
        locale: &str,
        parts: &[DurationPart],
        width: Width,
        whitespace: Whitespace,
    ) -> Option<String> {
        // Portable fallback for environments without ICU duration data.
        let chinese = matches!(locale, "zhCN" | "zhTW");
        let separator = if matches!(whitespace, Whitespace::Keep) && !chinese {
            " "
        } else {
            ""
        };
        let mut result = Vec::new();
        for part in parts {
            let (long, short, zh) = match part.unit {
                Unit::Second => ("second", "s", "\u{79d2}"),
                Unit::Minute => ("minute", "m", "\u{5206}"),
                Unit::Hour => ("hour", "h", "\u{5c0f}\u{65f6}"),
                Unit::Day => ("day", "d", "\u{5929}"),
            };
            let unit = if chinese {
                zh.to_owned()
            } else if matches!(width, Width::Wide) && part.value != 1. {
                format!("{long}s")
            } else if matches!(width, Width::Wide) {
                long.into()
            } else {
                short.into()
            };
            let value = self.format_number(locale, part.value)?;
            result.push(format!("{value}{separator}{unit}"));
        }
        Some(result.join(" "))
    }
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
    #[serde(default)]
    pub global_functions: std::collections::BTreeSet<String>,
    #[serde(default)]
    pub events: std::collections::BTreeSet<String>,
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

/// Inline texture/atlas placeholder slot inside measured text (`\u{fffc}` at `utf16_index`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextMeasureIcon {
    pub utf16_index: u32,
    pub width: f32,
    pub height: f32,
}

/// Text measurement request shared between headless layout and DirectWrite rendering.
#[derive(Debug, Clone)]
pub struct TextMeasureRequest<'a> {
    pub text: &'a str,
    pub font_key: &'a str,
    pub font_height: f32,
    pub line_spacing: f32,
    pub justify_h: crate::widget::TextJustify,
    pub max_width: Option<f32>,
    pub word_wrap: bool,
    pub inline_icons: &'a [TextMeasureIcon],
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
        use crate::widget::TextJustify;
        let measure_line = |text| {
            self.measure(&TextMeasureRequest {
                text,
                word_wrap: false,
                inline_icons: &[],
                ..req.clone()
            })
        };
        let line_height = measure_line("M").height;
        let mut y = 0.;
        let mut start = 0;
        let mut end = req.text.len();
        for (offset, ch) in req.text.char_indices() {
            let newline = ch == '\n';
            if newline
                || (req.word_wrap
                    && offset > start
                    && req.max_width.is_some_and(|width| {
                        measure_line(&req.text[start..offset + ch.len_utf8()]).width > width
                    }))
            {
                if byte < offset || (newline && byte == offset) {
                    end = offset;
                    break;
                }
                start = offset + usize::from(newline);
                y += line_height + req.line_spacing.max(0.);
            }
        }
        let mut x = measure_line(req.text.get(start..byte).unwrap_or("")).width;
        if let Some(width) = req.max_width
            && req.justify_h != TextJustify::Left
        {
            let slack = width - measure_line(&req.text[start..end]).width;
            x += if req.justify_h == TextJustify::Center {
                slack * 0.5
            } else {
                slack
            };
        }
        crate::UiRect::new(x, y, 1., line_height)
    }
}

/// Deterministic fallback measurer for unit tests when DirectWrite is not attached.
#[derive(Debug, Default)]
pub struct FallbackTextMeasurer;

impl TextMeasurer for FallbackTextMeasurer {
    fn measure(&self, req: &TextMeasureRequest<'_>) -> TextMetrics {
        let char_w = (req.font_height * 0.55).max(1.0);
        let base_line_h = (req.font_height * 1.25).max(1.0);
        let mut lines = 0u32;
        let mut max_w = 0.0f32;
        let mut total_h = 0.0f32;
        let mut utf16_pos = 0u32;
        let mut icon_cursor = 0usize;
        for (line_idx, raw_line) in req.text.split('\n').enumerate() {
            if line_idx > 0 {
                utf16_pos += 1;
            }
            let mut line_w = 0.0f32;
            let mut cur_line_h = base_line_h;
            for ch in raw_line.chars() {
                let (advance, glyph_h) = if ch == '\u{fffc}' {
                    while icon_cursor < req.inline_icons.len()
                        && req.inline_icons[icon_cursor].utf16_index < utf16_pos
                    {
                        icon_cursor += 1;
                    }
                    if let Some(ic) = req
                        .inline_icons
                        .get(icon_cursor)
                        .filter(|ic| ic.utf16_index == utf16_pos)
                    {
                        icon_cursor += 1;
                        (ic.width.max(0.0), ic.height.max(base_line_h))
                    } else {
                        (req.font_height, base_line_h)
                    }
                } else if ch.is_ascii() {
                    (char_w, base_line_h)
                } else {
                    (req.font_height, base_line_h)
                };
                utf16_pos += ch.len_utf16() as u32;
                if let Some(limit) = req.max_width
                    && req.word_wrap
                    && line_w > 0.0
                    && line_w + advance > limit
                {
                    max_w = max_w.max(line_w);
                    total_h += cur_line_h;
                    lines += 1;
                    line_w = advance;
                    cur_line_h = glyph_h;
                } else {
                    line_w += advance;
                    cur_line_h = cur_line_h.max(glyph_h);
                }
            }
            max_w = max_w.max(line_w);
            total_h += cur_line_h;
            lines += 1;
        }
        lines = lines.max(1);
        total_h = total_h.max(base_line_h) + req.line_spacing.max(0.) * (lines - 1) as f32;
        TextMetrics {
            width: max_w,
            height: total_h,
            line_count: lines,
            baseline: req.font_height * 0.8,
        }
    }
}
