use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strsim::levenshtein;

macro_rules! product_ids {
    ($($variant:ident => $code:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
        pub enum ProductId {
            $(#[serde(rename = $code)] $variant),+
        }

        impl ProductId {
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $code),+
                }
            }
        }
    };
}

product_ids! {
    Retail => "retail",
    Classic => "classic",
    ClassicEra => "classic-era",
    Titan => "titan",
    Forever => "forever",
    Anniversary => "anniversary",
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
                aliases: &["正式服", "零售服", ProductId::Retail.as_str(), "_retail_"],
                interfaces: &[120105, 120100],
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

/// Return up to `max` distinct candidates by case-insensitive edit distance.
///
/// Ties use lexical order so results also stay stable when candidates are reordered.
pub fn fuzzy_suggest(query: &str, candidates: &[&str], max: usize) -> Vec<String> {
    let query = query.to_lowercase();
    let mut ranked: Vec<_> = candidates
        .iter()
        .map(|&candidate| {
            let folded = candidate.to_lowercase();
            (levenshtein(&query, &folded), folded, candidate)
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
    let query = input.trim().to_lowercase();
    let mut ranked = Vec::new();
    for product in ProductCatalog::ALL.products {
        let mut distance = usize::MAX;
        for alias in product.aliases {
            let alias = alias.to_lowercase();
            if query == alias {
                return Ok(*product);
            }
            distance = distance.min(levenshtein(&query, &alias));
        }
        ranked.push((distance, product.id.as_str()));
    }

    ranked.sort_unstable();
    Err(ProductResolveError {
        input: input.to_owned(),
        suggestions: ranked
            .into_iter()
            .take(3)
            .map(|(_, code)| code.to_owned())
            .collect(),
    })
}
