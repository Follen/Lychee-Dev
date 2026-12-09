// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/cvars.rs, GPL-3.0-only).
use crate::{DataLookup, DataProvider, WorldState};
use std::collections::BTreeMap;
/// Runtime registrations store defaults. The world's map owns current overrides.
#[derive(Default)]
pub struct CVarStorage {
    defaults: BTreeMap<String, String>,
}
impl CVarStorage {
    pub fn register(&mut self, name: &str, default: &str) {
        self.defaults
            .entry(name.to_ascii_lowercase())
            .or_insert_with(|| default.to_owned());
    }
    pub fn default_value(&self, provider: &dyn DataProvider, name: &str) -> Option<String> {
        self.defaults
            .get(&name.to_ascii_lowercase())
            .cloned()
            .or_else(|| match provider.cvar_meta(name) {
                DataLookup::Found { value, .. } => Some(value.default_value),
                _ => None,
            })
    }
    pub fn get(
        &self,
        world: &WorldState,
        provider: &dyn DataProvider,
        name: &str,
    ) -> Option<String> {
        world
            .cvars
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
            .or_else(|| self.default_value(provider, name))
    }
    pub fn set(&self, world: &mut WorldState, name: &str, value: String) {
        if let Some((_, v)) = world
            .cvars
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
        {
            *v = value;
        } else {
            world.cvars.insert(name.to_owned(), value);
        }
    }
    pub fn bool_value(value: &str) -> bool {
        cached_integer_nonzero(value)
    }
}
/// Hex selection precedes whitespace/sign handling in the native cache parser.
fn cached_integer_nonzero(value: &str) -> bool {
    let (digits, radix) = if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        (hex, 16)
    } else {
        let trimmed = value.trim_start_matches(|ch: char| ch.is_ascii_whitespace());
        (
            trimmed
                .strip_prefix('+')
                .or_else(|| trimmed.strip_prefix('-'))
                .unwrap_or(trimmed),
            10,
        )
    };
    digits
        .chars()
        .map_while(|ch| ch.to_digit(radix))
        .any(|digit| digit != 0)
}

#[test]
fn native_cached_integer_truth_prefixes() {
    for value in ["-1", "+1", " 8", "08", "8 ", "8junk", "0x10", "0Xf"] {
        assert!(cached_integer_nonzero(value), "{value:?}");
    }
    for value in [
        "-0", "+0x10", "-0x10", " 0x10", "+ 1", "true", "false", "junk", "0x0junk",
    ] {
        assert!(!cached_integer_nonzero(value), "{value:?}");
    }
}
