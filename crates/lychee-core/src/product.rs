use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strsim::levenshtein;

macro_rules! string_ids {
    ($id:ident; $($variant:ident => $code:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
        pub enum $id {
            $(#[serde(rename = $code)] $variant),+
        }

        impl $id {
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $code),+
                }
            }
        }
    };
}

string_ids! { ProductId;
    Retail => "retail",
    Classic => "classic",
    ClassicEra => "classic-era",
    Titan => "titan",
    Forever => "forever",
    Anniversary => "anniversary",
}

impl ProductId {
    /// Inclusive numeric TOC interface range (`XXYYZZ`) owned by this product line.
    pub const fn interface_range(self) -> (u32, u32) {
        match self {
            Self::Retail => (120_000, 129_999),
            Self::Classic => (50_500, 50_599),
            Self::ClassicEra => (11_500, 11_599),
            Self::Titan => (38_000, 38_999),
            Self::Forever => (16_000, 16_999),
            Self::Anniversary => (20_500, 20_599),
        }
    }

    /// Whether `interface` belongs to this product line's interface band.
    pub const fn matches_interface(self, interface: u32) -> bool {
        let (min, max) = self.interface_range();
        interface >= min && interface <= max
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ProductSpec {
    pub id: ProductId,
    pub folder: &'static str,
    pub cdn: &'static str,
    pub source_ref: &'static str,
    pub aliases: &'static [&'static str],
    pub interfaces: &'static [u32],
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
pub struct ProductCatalog {
    pub products: &'static [ProductSpec],
}

impl ProductCatalog {
    pub const ALL: Self = Self {
        products: &[
            ProductSpec {
                id: ProductId::Retail,
                folder: "_retail_",
                cdn: "wow",
                source_ref: "live",
                aliases: &[
                    "正式服",
                    "零售服",
                    "国服正式服",
                    ProductId::Retail.as_str(),
                    "_retail_",
                ],
                interfaces: &[120107, 120105, 120100],
            },
            ProductSpec {
                id: ProductId::Classic,
                folder: "_classic_",
                cdn: "wow_classic",
                source_ref: "classic",
                aliases: &[
                    "怀旧服",
                    "大灾变",
                    "熊猫人",
                    "熊猫人服",
                    "mop",
                    ProductId::Classic.as_str(),
                    "_classic_",
                ],
                interfaces: &[50504],
            },
            ProductSpec {
                id: ProductId::ClassicEra,
                folder: "_classic_era_",
                cdn: "wow_classic_era",
                source_ref: "classic_era",
                aliases: &[
                    "60永久怀旧",
                    "永久60",
                    "经典旧世",
                    "60怀旧",
                    ProductId::ClassicEra.as_str(),
                    "_classic_era_",
                ],
                interfaces: &[11509],
            },
            ProductSpec {
                id: ProductId::Titan,
                folder: "_classic_titan_",
                cdn: "wow_classic_titan",
                source_ref: "classic_titan",
                aliases: &[
                    "泰坦重铸",
                    "时光服",
                    "国服时光",
                    "wlk",
                    "wotlk",
                    "Titan Reforge",
                    ProductId::Titan.as_str(),
                    "_classic_titan_",
                ],
                interfaces: &[38002],
            },
            ProductSpec {
                id: ProductId::Forever,
                folder: "_forever_",
                cdn: "wowf",
                source_ref: "forever",
                aliases: &[
                    "无限服",
                    "国服无限服",
                    ProductId::Forever.as_str(),
                    "wowf",
                    "_forever_",
                ],
                interfaces: &[16001],
            },
            ProductSpec {
                id: ProductId::Anniversary,
                folder: "_anniversary_",
                cdn: "wow_anniversary",
                source_ref: "classic_anniversary",
                aliases: &[
                    "周年服",
                    "20周年服",
                    "tbc",
                    ProductId::Anniversary.as_str(),
                    "_anniversary_",
                ],
                interfaces: &[20506],
            },
        ],
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductResolveError {
    pub input: String,
    pub suggestions: Vec<String>,
}

impl fmt::Display for ProductResolveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "unknown product {:?}", self.input)
    }
}

impl std::error::Error for ProductResolveError {}

/// Score a case-folded query against a case-folded candidate.
///
/// Lower scores are closer matches; `None` means the candidate falls below the
/// similarity threshold and should not be suggested.
fn match_score(query: &str, candidate: &str) -> Option<(u8, usize, usize)> {
    if query.is_empty() || candidate.is_empty() {
        return None;
    }
    if query == candidate {
        return Some((0, 0, 0));
    }
    let q_len = query.chars().count();
    let c_len = candidate.chars().count();

    // Exact segment match in multi-word candidates (e.g. "doctor" -> "live doctor").
    if candidate.contains(' ') && candidate.split_whitespace().any(|part| part == query) {
        return Some((1, c_len.saturating_sub(q_len), 0));
    }

    // Prefix or meaningful substring match.
    let min_sub = if query.is_ascii() { 2 } else { 1 };
    if q_len >= min_sub {
        if candidate.starts_with(query) || query.starts_with(candidate) {
            let diff = c_len.abs_diff(q_len);
            if diff <= q_len.max(c_len) * 3 / 4 || c_len <= q_len + 4 {
                return Some((2, diff, levenshtein(query, candidate)));
            }
        }
        if candidate.contains(query) && c_len <= q_len * 3 + 4 {
            return Some((
                3,
                c_len.saturating_sub(q_len),
                levenshtein(query, candidate),
            ));
        }
    }

    // Whole-string edit distance with similarity threshold.
    let dist = levenshtein(query, candidate);
    if within_edit_threshold(dist, q_len, c_len) {
        return Some((4, dist, c_len.abs_diff(q_len)));
    }

    // Segment-level edit distance for multi-word candidates (e.g. "doctr" -> "live doctor").
    if candidate.contains(' ') {
        let mut best: Option<(usize, usize)> = None;
        for part in candidate.split_whitespace() {
            let p_len = part.chars().count();
            let part_dist = levenshtein(query, part);
            if within_edit_threshold(part_dist, q_len, p_len) {
                let score = (part_dist, c_len.abs_diff(q_len));
                best = Some(best.map_or(score, |prev| prev.min(score)));
            }
        }
        if let Some((part_dist, diff)) = best {
            return Some((5, part_dist, diff));
        }
    }

    None
}

fn within_edit_threshold(dist: usize, left_len: usize, right_len: usize) -> bool {
    let max_len = left_len.max(right_len);
    if max_len == 0 || dist == 0 {
        return dist == 0 && max_len > 0;
    }
    if max_len <= 2 {
        return dist == 1 && left_len.min(right_len) >= 1 && max_len == 2;
    }
    // Require at least ~50% similarity (and cap total edits for very long strings).
    dist <= 4 && dist * 2 <= max_len
}

/// Strip generic Chinese/English boilerplate tokens so distinctive product terms dominate ranking.
fn product_stem(text: &str) -> String {
    let mut s = text.trim().to_lowercase();
    for generic in ["国服", "魔兽世界", "魔兽", "服务器", "服", "wow_", "_"] {
        s = s.replace(generic, "");
    }
    s.trim().to_owned()
}

/// Return up to `max` distinct close candidates by similarity and edit distance.
///
/// Unrelated or empty queries return an empty list instead of padding with arbitrary candidates.
/// Ties use lexical order so results stay stable when candidates are reordered.
pub fn fuzzy_suggest(query: &str, candidates: &[&str], max: usize) -> Vec<String> {
    let query = query.trim().to_lowercase();
    if query.is_empty() || max == 0 {
        return Vec::new();
    }
    let mut ranked: Vec<_> = candidates
        .iter()
        .filter_map(|&candidate| {
            let folded = candidate.to_lowercase();
            let score = match_score(&query, &folded)?;
            Some((score, folded, candidate))
        })
        .collect();
    ranked.sort_unstable();

    ranked.dedup_by(|left, right| left.1 == right.1);
    ranked
        .into_iter()
        .take(max)
        .map(|(_, _, candidate)| candidate.to_owned())
        .collect()
}

/// Resolve an exact code or a case-insensitive alias. Suggestions always use canonical IDs.
pub fn resolve_product(input: &str) -> Result<ProductSpec, ProductResolveError> {
    let query = input.trim();
    for product in ProductCatalog::ALL.products {
        if product
            .aliases
            .iter()
            .any(|alias| alias.eq_ignore_ascii_case(query))
        {
            return Ok(*product);
        }
    }

    Err(ProductResolveError {
        input: input.to_owned(),
        suggestions: alias_suggestions(
            &query.to_lowercase(),
            ProductCatalog::ALL
                .products
                .iter()
                .map(|p| (p.id.as_str(), p.aliases)),
        ),
    })
}

fn alias_suggestions(
    query: &str,
    candidates: impl Iterator<Item = (&'static str, &'static [&'static str])>,
) -> Vec<String> {
    if query.is_empty() {
        return Vec::new();
    }
    let query_stem = product_stem(query);
    let mut ranked = Vec::new();
    for (id, aliases) in candidates {
        let mut best: Option<(u8, u8, usize, usize)> = None;
        for alias in aliases {
            let alias_folded = alias.to_lowercase();
            // Distinctive-stem matches rank ahead of generic-token matches (e.g. "国服时光服" -> titan, not forever).
            if !query_stem.is_empty() {
                let alias_stem = product_stem(&alias_folded);
                if let Some((tier, d1, d2)) = match_score(&query_stem, &alias_stem) {
                    let candidate = (0u8, tier, d1, d2);
                    best = Some(best.map_or(candidate, |prev| prev.min(candidate)));
                }
            }
            if let Some((tier, d1, d2)) = match_score(query, &alias_folded) {
                // Only accept full-string matches when the distinctive stem isn't completely disjoint.
                let alias_stem = product_stem(&alias_folded);
                let stem_compatible = query_stem.is_empty()
                    || alias_stem.is_empty()
                    || match_score(&query_stem, &alias_stem).is_some()
                    || query_stem.chars().any(|c| alias_stem.contains(c));
                if stem_compatible {
                    let candidate = (1u8, tier, d1, d2);
                    best = Some(best.map_or(candidate, |prev| prev.min(candidate)));
                }
            }
        }
        if let Some(score) = best {
            ranked.push((score, id));
        }
    }

    ranked.sort_unstable();
    ranked
        .into_iter()
        .take(3)
        .map(|(_, code)| code.to_owned())
        .collect()
}

string_ids! { ChannelId;
    Retail => "retail",
    Classic => "classic",
    ClassicEra => "classic-era",
    Titan => "titan",
    Forever => "forever",
    Anniversary => "anniversary",
    Ptr => "ptr",
    Ptr2 => "ptr2",
    Beta => "beta",
    ClassicPtr => "classic-ptr",
    ClassicBeta => "classic-beta",
    ClassicEraPtr => "classic-era-ptr",
}

/// An installed or downloadable release channel and its optional publishing identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ChannelSpec {
    pub id: ChannelId,
    pub product: Option<ProductId>,
    pub source_family: ProductId,
    pub folder: &'static str,
    pub cdn: &'static str,
    pub source_ref: &'static str,
    pub aliases: &'static [&'static str],
    pub interfaces: &'static [u32],
}

impl ChannelSpec {
    const fn live(spec: ProductSpec) -> Self {
        Self {
            id: match spec.id {
                ProductId::Retail => ChannelId::Retail,
                ProductId::Classic => ChannelId::Classic,
                ProductId::ClassicEra => ChannelId::ClassicEra,
                ProductId::Titan => ChannelId::Titan,
                ProductId::Forever => ChannelId::Forever,
                ProductId::Anniversary => ChannelId::Anniversary,
            },
            product: Some(spec.id),
            source_family: spec.id,
            folder: spec.folder,
            cdn: spec.cdn,
            source_ref: spec.source_ref,
            aliases: spec.aliases,
            interfaces: spec.interfaces,
        }
    }

    pub const fn as_product(&self) -> Option<ProductId> {
        self.product
    }
    pub const fn is_test_channel(&self) -> bool {
        self.product.is_none()
    }
    pub const fn source_family(&self) -> ProductId {
        self.source_family
    }
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
pub struct ChannelCatalog {
    pub channels: &'static [ChannelSpec],
}

impl ChannelCatalog {
    pub const ALL: Self = Self {
        channels: &[
            ChannelSpec::live(ProductCatalog::ALL.products[0]),
            ChannelSpec::live(ProductCatalog::ALL.products[1]),
            ChannelSpec::live(ProductCatalog::ALL.products[2]),
            ChannelSpec::live(ProductCatalog::ALL.products[3]),
            ChannelSpec::live(ProductCatalog::ALL.products[4]),
            ChannelSpec::live(ProductCatalog::ALL.products[5]),
            ChannelSpec {
                id: ChannelId::Ptr,
                product: None,
                folder: "_ptr_",
                cdn: "wowt",
                source_ref: "ptr",
                source_family: ProductId::Retail,
                aliases: &["ptr", "测试服", "正式服ptr", "retail-ptr", "wowt", "_ptr_"],
                interfaces: &[],
            },
            ChannelSpec {
                id: ChannelId::Ptr2,
                product: None,
                folder: "_xptr_",
                cdn: "wowxptr",
                source_ref: "ptr2",
                source_family: ProductId::Retail,
                aliases: &[
                    "ptr2",
                    "xptr",
                    "正式服ptr2",
                    "retail-ptr2",
                    "wowxptr",
                    "_xptr_",
                ],
                interfaces: &[],
            },
            ChannelSpec {
                id: ChannelId::Beta,
                product: None,
                folder: "_beta_",
                cdn: "wow_beta",
                source_ref: "beta",
                source_family: ProductId::Retail,
                aliases: &[
                    "beta",
                    "测试beta",
                    "正式服beta",
                    "retail-beta",
                    "wow_beta",
                    "_beta_",
                ],
                interfaces: &[],
            },
            ChannelSpec {
                id: ChannelId::ClassicPtr,
                product: None,
                folder: "_classic_ptr_",
                cdn: "wow_classic_ptr",
                source_ref: "classic_ptr",
                source_family: ProductId::Classic,
                aliases: &[
                    "classic-ptr",
                    "classic_ptr",
                    "怀旧服ptr",
                    "wow_classic_ptr",
                    "_classic_ptr_",
                ],
                interfaces: &[],
            },
            ChannelSpec {
                id: ChannelId::ClassicBeta,
                product: None,
                folder: "_classic_beta_",
                cdn: "wow_classic_beta",
                source_ref: "classic_beta",
                source_family: ProductId::Classic,
                aliases: &[
                    "classic-beta",
                    "classic_beta",
                    "怀旧服beta",
                    "wow_classic_beta",
                    "_classic_beta_",
                ],
                interfaces: &[],
            },
            ChannelSpec {
                id: ChannelId::ClassicEraPtr,
                product: None,
                folder: "_classic_era_ptr_",
                cdn: "wow_classic_era_ptr",
                source_ref: "classic_era_ptr",
                source_family: ProductId::ClassicEra,
                aliases: &[
                    "classic-era-ptr",
                    "classic_era_ptr",
                    "60怀旧ptr",
                    "wow_classic_era_ptr",
                    "_classic_era_ptr_",
                ],
                interfaces: &[],
            },
        ],
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelResolveError {
    pub input: String,
    pub suggestions: Vec<String>,
}

impl fmt::Display for ChannelResolveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "unknown channel {:?}", self.input)
    }
}

impl std::error::Error for ChannelResolveError {}

/// Resolve a live, PTR or beta channel by its exact case-insensitive alias.
pub fn resolve_channel(input: &str) -> Result<ChannelSpec, ChannelResolveError> {
    let channels = ChannelCatalog::ALL.channels;
    channels
        .iter()
        .copied()
        .find(|spec| {
            spec.aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(input.trim()))
        })
        .ok_or_else(|| ChannelResolveError {
            input: input.to_owned(),
            suggestions: alias_suggestions(
                &input.trim().to_lowercase(),
                channels.iter().map(|c| (c.id.as_str(), c.aliases)),
            ),
        })
}

#[cfg(test)]
mod channel_tests {
    use super::*;

    #[test]
    fn misspelled_channel_aliases_suggest_canonical_ids() {
        for (input, id) in [("测试服x", "ptr"), ("国服时光x", "titan")] {
            assert_eq!(
                resolve_channel(input)
                    .unwrap_err()
                    .suggestions
                    .first()
                    .map(String::as_str),
                Some(id)
            );
        }
    }

    #[test]
    fn all_aliases_resolve_without_expanding_publishable_products() {
        for product in ProductCatalog::ALL.products {
            for alias in product.aliases {
                let channel = resolve_channel(alias).unwrap();
                assert_eq!(channel.as_product(), Some(product.id));
                assert_eq!(channel.source_family(), product.id);
                assert!(!channel.is_test_channel());
            }
        }
        assert_eq!(ChannelCatalog::ALL.channels.len(), 12);
        for spec in ChannelCatalog::ALL
            .channels
            .iter()
            .filter(|spec| spec.is_test_channel())
        {
            for alias in spec.aliases {
                assert_eq!(resolve_channel(alias).unwrap(), *spec);
                assert!(resolve_product(alias).is_err());
            }
        }
        assert_eq!(resolve_channel("ptr").unwrap().as_product(), None);
    }
}
