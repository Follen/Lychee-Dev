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

impl ProductId {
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
    const fn live(id: ChannelId, spec: ProductSpec) -> Self {
        Self {
            id,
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

macro_rules! catalog {
    (products { $( $id:ident($code:literal, $folder:literal, $cdn:literal, $source:literal)
        $range:tt $interfaces:tt [$($alias:literal),*] $(+ $extra:literal)?; )+
     } test_channels { $( $test:ident($test_code:literal, $test_folder:literal, $test_cdn:literal, $test_ref:literal)
        $family:ident [$($test_alias:literal),*]; )+ }
    ) => {
        string_ids! { ProductId; $($id => $code),+ }
        string_ids! { ChannelId; $($id => $code,)+ $($test => $test_code),+ }

        impl ProductId {
            /// Inclusive numeric TOC interface range (`XXYYZZ`) owned by this product line.
            pub const fn interface_range(self) -> (u32, u32) {
                match self { $(Self::$id => $range),+ }
            }

            const fn spec(self) -> ProductSpec {
                match self { $(Self::$id => ProductSpec {
                    id: self, folder: $folder, cdn: $cdn, source_ref: $source,
                    aliases: &[$($alias,)* $code, $($extra,)? $folder],
                    interfaces: &$interfaces,
                }),+ }
            }
        }

        impl ProductCatalog {
            pub const ALL: Self = Self { products: &[$(ProductId::$id.spec()),+] };
        }

        impl ChannelCatalog {
            pub const ALL: Self = Self {
                channels: &[
                    $(ChannelSpec::live(ChannelId::$id, ProductId::$id.spec()),)+
                    $(ChannelSpec {
                        id: ChannelId::$test, product: None, source_family: ProductId::$family,
                        folder: $test_folder, cdn: $test_cdn, source_ref: $test_ref,
                        aliases: &[$test_code, $($test_alias,)* $test_cdn, $test_folder],
                        interfaces: &[],
                    }),+
                ],
            };
        }
    };
}

catalog! {
    products {
        Retail("retail", "_retail_", "wow", "live")
            (120_000, 129_999) [120107, 120105, 120100] ["正式服", "零售服", "国服正式服"];
        Classic("classic", "_classic_", "wow_classic", "classic")
            (50_500, 50_599) [50504] ["怀旧服", "大灾变", "熊猫人", "熊猫人服", "mop"];
        ClassicEra("classic-era", "_classic_era_", "wow_classic_era", "classic_era")
            (11_500, 11_599) [11509] ["60永久怀旧", "永久60", "经典旧世", "60怀旧"];
        Titan("titan", "_classic_titan_", "wow_classic_titan", "classic_titan")
            (38_000, 38_999) [38002] ["泰坦重铸", "时光服", "国服时光", "wlk", "wotlk", "Titan Reforge"];
        Forever("forever", "_forever_", "wowf", "forever")
            (16_000, 16_999) [16001] ["无限服", "国服无限服"] + "wowf";
        Anniversary("anniversary", "_anniversary_", "wow_anniversary", "classic_anniversary")
            (20_500, 20_599) [20506] ["周年服", "20周年服", "tbc"];
    }
    test_channels {
        Ptr("ptr", "_ptr_", "wowt", "ptr") Retail ["测试服", "正式服ptr", "retail-ptr"];
        Ptr2("ptr2", "_xptr_", "wowxptr", "ptr2") Retail ["xptr", "正式服ptr2", "retail-ptr2"];
        Beta("beta", "_beta_", "wow_beta", "beta") Retail ["测试beta", "正式服beta", "retail-beta"];
        ClassicPtr("classic-ptr", "_classic_ptr_", "wow_classic_ptr", "classic_ptr")
            Classic ["classic_ptr", "怀旧服ptr"];
        ForeverPtr("forever-ptr", "_classic_beta_", "wow_classic_beta", "forever_ptr")
            Forever ["forever ptr", "forever_ptr", "无限服ptr", "国服无限服ptr", "无限服测试服"];
        ClassicEraPtr("classic-era-ptr", "_classic_era_ptr_", "wow_classic_era_ptr", "classic_era_ptr")
            ClassicEra ["classic_era_ptr", "60怀旧ptr"];
    }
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

    #[test]
    fn forever_ptr_aliases_map_to_forever_family_and_wow_classic_beta_cdn() {
        for alias in [
            "forever ptr",
            "FOREVER PTR",
            "forever-ptr",
            "forever_ptr",
            "无限服ptr",
            "国服无限服ptr",
            "无限服测试服",
            "wow_classic_beta",
            "_classic_beta_",
        ] {
            let spec = resolve_channel(alias).unwrap();
            assert_eq!(spec.id, ChannelId::ForeverPtr, "{alias}");
            assert_eq!(spec.product, None);
            assert_eq!(spec.source_family, ProductId::Forever);
            assert_eq!(spec.folder, "_classic_beta_");
            assert_eq!(spec.cdn, "wow_classic_beta");
            assert_eq!(spec.source_ref, "forever_ptr");
            assert!(resolve_product(alias).is_err(), "{alias}");
        }
        assert!(resolve_channel("classic-beta").is_err());
    }
}
