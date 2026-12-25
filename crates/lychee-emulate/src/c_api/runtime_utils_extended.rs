use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::methods::{create_table, val_to_string};
use crate::lua_api::{sim, sim_mut};
use lychee_core::ChannelId;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaApiMut, LuaResult, Val};

#[derive(Default, Clone)]
pub struct RuntimeUtilsState {
    pub european_numbers: bool,
    pub sd_hd_toggle_sd: bool,
    pub forever_preset: Option<u32>,
    pub splash_already_shown: bool,
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    let (ch, family, c_intl_public) = {
        let h = sim(state)?;
        (
            h.profile.channel,
            h.profile.source_family,
            h.profile.caps.c_intl_public,
        )
    };
    let is_modern = family.is_mainline_family() || family == crate::SourceFamily::Forever;
    let is_modern_non_beta = matches!(
        ch,
        ChannelId::Retail
            | ChannelId::Ptr
            | ChannelId::Ptr2
            | ChannelId::Forever
            | ChannelId::ForeverPtr
    );

    install_secrets(state, ch, is_modern)?;
    install_string_util(state, ch, is_modern_non_beta)?;
    install_game_rules(state, ch, is_modern_non_beta)?;
    if c_intl_public {
        install_intl(state)?;
    }
    install_high_freq_globals(state)?;
    Ok(())
}

fn install_secrets(state: &mut LuaState, ch: ChannelId, is_modern: bool) -> LuaResult<()> {
    // Expose full C_Secrets surface across all 12 channels (retail/ptr/forever/classic).
    c_ns!(state, "C_Secrets", {
        "HasSecretRestrictions" => |s| {
            let v = sim(s)?.profile.caps.secret_values_12_0;
            v.into_stack(s)
        },
        "ShouldAurasBeSecret" => |s| {
            let v = sim(s)?.gameplay.secrecy.auras;
            v.into_stack(s)
        },
        "ShouldCooldownsBeSecret" => |s| {
            let v = sim(s)?.gameplay.secrecy.cooldowns;
            v.into_stack(s)
        },
        "ShouldActionCooldownBeSecret" => |s| {
            let _slot = Option::<u32>::from_stack(s, 1)?;
            let v = sim(s)?.gameplay.secrecy.cooldowns;
            v.into_stack(s)
        },
        "ShouldSpellAuraBeSecret" => |s| {
            let _id = stack_val(s, 1);
            let v = sim(s)?.gameplay.secrecy.auras;
            v.into_stack(s)
        },
        "ShouldSpellCooldownBeSecret" => |s| {
            let _id = stack_val(s, 1);
            let v = sim(s)?.gameplay.secrecy.cooldowns;
            v.into_stack(s)
        },
        "ShouldTotemSlotBeSecret" => |s| {
            let _slot = Option::<u32>::from_stack(s, 1)?;
            let v = sim(s)?.gameplay.secrecy.cooldowns;
            v.into_stack(s)
        },
        "ShouldTotemSpellBeSecret" => |s| {
            let _id = Option::<u32>::from_stack(s, 1)?;
            let v = sim(s)?.gameplay.secrecy.cooldowns;
            v.into_stack(s)
        },
        "ShouldUnitAuraIndexBeSecret" => |s| {
            let v = sim(s)?.gameplay.secrecy.auras;
            v.into_stack(s)
        },
        "ShouldUnitAuraInstanceBeSecret" => |s| {
            let v = sim(s)?.gameplay.secrecy.auras;
            v.into_stack(s)
        },
        "ShouldUnitAuraSlotBeSecret" => |s| {
            let v = sim(s)?.gameplay.secrecy.auras;
            v.into_stack(s)
        },
        "ShouldUnitComparisonBeSecret" => |s| {
            let u1 = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
            let u2 = val_to_string(s, stack_val(s, 2)).unwrap_or_default();
            let secret = {
                let h = sim(s)?;
                [&u1, &u2].iter().any(|tok| {
                    h.world
                        .units
                        .get(*tok)
                        .is_some_and(|u| h.gameplay.secrecy.hidden_unit_guids.contains(&u.guid))
                })
            };
            secret.into_stack(s)
        },
        "ShouldUnitHealthMaxBeSecret" => |s| {
            let v = sim(s)?.gameplay.secrecy.stats;
            v.into_stack(s)
        },
        "ShouldUnitPowerBeSecret" => |s| {
            let v = sim(s)?.gameplay.secrecy.stats;
            v.into_stack(s)
        },
        "ShouldUnitPowerMaxBeSecret" => |s| {
            let v = sim(s)?.gameplay.secrecy.stats;
            v.into_stack(s)
        },
        "ShouldUnitSpellCastBeSecret" => |s| {
            let tok = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
            let secret = {
                let h = sim(s)?;
                h.world
                    .units
                    .get(&tok)
                    .is_some_and(|u| h.gameplay.secrecy.hidden_unit_guids.contains(&u.guid))
            };
            secret.into_stack(s)
        },
        "ShouldUnitThreatStateBeSecret" => |s| {
            let v = sim(s)?.gameplay.secrecy.stats;
            v.into_stack(s)
        },
        "ShouldUnitThreatValuesBeSecret" => |s| {
            let v = sim(s)?.gameplay.secrecy.stats;
            v.into_stack(s)
        },
        "GetPowerTypeSecrecy" => |s| {
            let lvl: u32 = if sim(s)?.gameplay.secrecy.stats { 1 } else { 0 };
            lvl.into_stack(s)
        },
        "GetSpellCastSecrecy" => |s| {
            let lvl: u32 = if sim(s)?.gameplay.secrecy.cooldowns { 1 } else { 0 };
            lvl.into_stack(s)
        },
        "GetSpellCooldownSecrecy" => |s| {
            let lvl: u32 = if sim(s)?.gameplay.secrecy.cooldowns { 1 } else { 0 };
            lvl.into_stack(s)
        },
    })?;
    if !sim(state)?.profile.source_family.is_mainline_family() {
        // Also provide the 3 base C_Secrets helpers on non-mainline (Forever/Classic) where documented
        c_ns!(state, "C_Secrets", {
            "ShouldUnitSpellCastingBeSecret" => |s| {
                let tok = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
                let secret = {
                    let h = sim(s)?;
                    h.world
                        .units
                        .get(&tok)
                        .is_some_and(|u| h.gameplay.secrecy.hidden_unit_guids.contains(&u.guid))
                };
                secret.into_stack(s)
            },
            "ShouldUnitIdentityBeSecret" => |s| {
                let tok = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
                let secret = {
                    let h = sim(s)?;
                    h.world
                        .units
                        .get(&tok)
                        .is_some_and(|u| h.gameplay.secrecy.hidden_unit_guids.contains(&u.guid))
                };
                secret.into_stack(s)
            },
            "GetSpellAuraSecrecy" => |s| {
                let lvl: u32 = if sim(s)?.gameplay.secrecy.auras { 1 } else { 0 };
                lvl.into_stack(s)
            },
        })?;
    }
    if ch != ChannelId::Beta {
        c_ns!(state, "C_Secrets", {
            "CanCompareUnitTokens" => |s| {
                let u1 = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
                let u2 = val_to_string(s, stack_val(s, 2)).unwrap_or_default();
                let ok = {
                    let h = sim(s)?;
                    ![&u1, &u2].iter().any(|tok| {
                        h.world
                            .units
                            .get(*tok)
                            .is_some_and(|u| h.gameplay.secrecy.hidden_unit_guids.contains(&u.guid))
                    })
                };
                ok.into_stack(s)
            },
            "ShouldUnitStatsBeSecret" => |s| {
                let v = sim(s)?.gameplay.secrecy.stats;
                v.into_stack(s)
            },
        })?;
    }
    if is_modern {
        c_ns!(state, "C_Secrets", {
            "ShouldSpellBookItemCooldownBeSecret" => |s| {
                let v = sim(s)?.gameplay.secrecy.cooldowns;
                v.into_stack(s)
            },
        })?;
    }
    Ok(())
}

fn format_grouped_number(n: f64, european: bool) -> String {
    if !n.is_finite() {
        return "0".into();
    }
    let neg = n < 0.0;
    let abs = n.abs();
    let int_part = abs.trunc() as u64;
    let s = int_part.to_string();
    let sep = if european { '.' } else { ',' };
    let mut out = String::with_capacity(s.len() + s.len() / 3 + 2);
    if neg {
        out.push('-');
    }
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(b as char);
    }
    out
}

fn abbreviate_number(n: f64) -> String {
    let abs = n.abs();
    let sign = if n < 0.0 { "-" } else { "" };
    if abs >= 1_000_000_000.0 {
        format!("{sign}{:.1}B", abs / 1_000_000_000.0)
    } else if abs >= 1_000_000.0 {
        format!("{sign}{:.1}M", abs / 1_000_000.0)
    } else if abs >= 10_000.0 {
        format!("{sign}{:.1}K", abs / 1_000.0)
    } else {
        format!("{sign}{}", abs.round() as i64)
    }
}

fn install_string_util(
    state: &mut LuaState,
    ch: ChannelId,
    is_modern_non_beta: bool,
) -> LuaResult<()> {
    // Ensure non-modern channels also have the core C_StringUtil helpers documented on all 12 channels
    let is_classic = sim(state)?.profile.source_family.is_classic_family();
    if is_classic {
        c_ns!(state, "C_StringUtil", {
            "EscapeLuaFormatString" => crate::c_api::string_encoding::c_string_util_escape_lua_format_string,
            "EscapeLuaPatterns" => crate::c_api::string_encoding::c_string_util_escape_lua_patterns,
            "WrapString" => crate::c_api::string_encoding::c_string_util_wrap_string,
            "RemoveContiguousSpaces" => |s| {
                let text = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
                let max_spaces = Option::<u32>::from_stack(s, 2)?.unwrap_or(1) as usize;
                let mut out = String::with_capacity(text.len());
                let mut run = 0_usize;
                for c in text.chars() {
                    if c == ' ' {
                        run += 1;
                        if run <= max_spaces {
                            out.push(c);
                        }
                    } else {
                        run = 0;
                        out.push(c);
                    }
                }
                out.into_stack(s)
            },
            "TruncateWhenZero" => |s| {
                let n = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0);
                let out = if n == 0.0 { String::new() } else { format!("{}", n as i64) };
                out.into_stack(s)
            },
            "StripHyperlinks" => |s| {
                let text = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
                let stripped = crate::c_api::string_encoding::hyperlinks::strip_hyperlinks(
                    &text,
                    &crate::c_api::string_encoding::hyperlinks::StripHyperlinksOptions::default(),
                );
                stripped.into_stack(s)
            },
            "FloorToNearestString" => |s| {
                let n = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0);
                format!("{}", n.floor() as i64).into_stack(s)
            },
            "RoundToNearestString" => |s| {
                let n = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0);
                format!("{}", n.round() as i64).into_stack(s)
            },
        })?;
    }

    if ch != ChannelId::Beta {
        c_ns!(state, "C_StringUtil", {
            "AbbreviateLargeNumbers" => |s| {
                let n = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0);
                abbreviate_number(n).into_stack(s)
            },
            "AbbreviateNumbers" => |s| {
                let n = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0);
                abbreviate_number(n).into_stack(s)
            },
            "CreateAbbreviateConfig" => |s| {
                let data = stack_val(s, 1);
                if matches!(data, Val::Table(_)) {
                    data.into_stack(s)
                } else {
                    create_table(s).into_stack(s)
                }
            },
            "CreateNumericRuleFormatter" => create_numeric_rule_formatter,
            "DeclineName" => |s| {
                let name = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
                name.into_stack(s)
            },
            "GetNumDeclensionSets" => |s| 0_u32.into_stack(s),
            "GetDefaultAbbreviationBreakpoints" => |s| {
                json_to_lua_value(
                    s,
                    serde_json::json!([
                        { "breakpoint": 1000000000, "abbreviation": "B", "significandDivisor": 100000000, "fractionDivisor": 10 },
                        { "breakpoint": 1000000, "abbreviation": "M", "significandDivisor": 100000, "fractionDivisor": 10 },
                        { "breakpoint": 1000, "abbreviation": "K", "significandDivisor": 100, "fractionDivisor": 10 }
                    ]),
                )
                .into_stack(s)
            },
            "IsEuropeanNumbers" => |s| {
                let v = sim(s)?.gameplay.runtime_utils.european_numbers;
                v.into_stack(s)
            },
            "SetEuropeanNumbers" => |s| {
                let v = Option::<bool>::from_stack(s, 1)?.unwrap_or(false);
                sim_mut(s)?.gameplay.runtime_utils.european_numbers = v;
                Ok(0)
            },
        })?;
    }

    if is_modern_non_beta {
        c_ns!(state, "C_StringUtil", {
            "BreakUpLargeNumbers" => |s| {
                let n = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0);
                let eu = sim(s)?.gameplay.runtime_utils.european_numbers;
                format_grouped_number(n, eu).into_stack(s)
            },
            "CaseAccentInsensitiveParse" => |s| {
                let name = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
                name.to_lowercase().into_stack(s)
            },
            "LocalizedClassList" => |s| {
                let _female = Option::<bool>::from_stack(s, 1)?.unwrap_or(false);
                json_to_lua_value(
                    s,
                    serde_json::json!({
                        "WARRIOR": "Warrior",
                        "PALADIN": "Paladin",
                        "HUNTER": "Hunter",
                        "ROGUE": "Rogue",
                        "PRIEST": "Priest",
                        "DEATHKNIGHT": "Death Knight",
                        "SHAMAN": "Shaman",
                        "MAGE": "Mage",
                        "WARLOCK": "Warlock",
                        "MONK": "Monk",
                        "DRUID": "Druid",
                        "DEMONHUNTER": "Demon Hunter",
                        "EVOKER": "Evoker",
                    }),
                )
                .into_stack(s)
            },
        })?;
    }

    Ok(())
}

fn install_game_rules(
    state: &mut LuaState,
    ch: ChannelId,
    is_modern_non_beta: bool,
) -> LuaResult<()> {
    c_ns!(state, "C_GameRules", {
        "GetCurrentEventRealmQueues" => |s| 0_u32.into_stack(s),
        "GetCurrentGameModeDisplayInfo" => |_| Ok(0),
        "GetCurrentGameModeRecordID" => |s| 1_u32.into_stack(s),
        "GetDisplayedGameModeRecordIDAtIndex" => |s| 1_u32.into_stack(s),
        "GetGameModeDisplayInfoByRecordID" => |_| Ok(0),
        "GetGameModePromoGlobalString" => |s| "".into_stack(s),
        "GetNumDisplayedGameModes" => |s| 1_u32.into_stack(s),
        "IsCharacterlessLoginActive" => |s| false.into_stack(s),
        "IsClassAllowedForGameMode" => |s| {
            let cid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            (1..=13).contains(&cid).into_stack(s)
        },
        "IsGameModeEnabled" => |s| true.into_stack(s),
        "IsMultiActionBarVisibilityForced" => |s| false.into_stack(s),
        "IsPersonalResourceDisplayEnabled" => |s| true.into_stack(s),
    })?;

    if is_modern_non_beta {
        c_ns!(state, "C_GameRules", {
            "SetForeverExperiencePresetPreLogin" => |s| {
                let v = Option::<u32>::from_stack(s, 1)?;
                sim_mut(s)?.gameplay.forever_experience_preset = v;
                Ok(0)
            },
            "SetForeverExperiencePresetPostLogin" => |s| {
                let v = Option::<u32>::from_stack(s, 1)?;
                sim_mut(s)?.gameplay.forever_experience_preset = v;
                Ok(0)
            },
            "IsSDHDToggleEnabled" => |s| {
                let v = sim(s)?.gameplay.runtime_utils.sd_hd_toggle_sd;
                v.into_stack(s)
            },
            "SetSDHDToggleValue" => |s| {
                let v = Option::<bool>::from_stack(s, 1)?.unwrap_or(false);
                sim_mut(s)?.gameplay.runtime_utils.sd_hd_toggle_sd = v;
                Ok(0)
            },
        })?;
    }

    if matches!(ch, ChannelId::Retail | ChannelId::Ptr | ChannelId::Ptr2) {
        c_ns!(state, "C_GameRules", {
            "SetAlreadyShownOnce" => |s| {
                let v = Option::<bool>::from_stack(s, 1)?.unwrap_or(false);
                sim_mut(s)?.gameplay.runtime_utils.splash_already_shown = v;
                Ok(0)
            },
            "ShouldShowGameModeSplashScreen" => |s| {
                let show = !sim(s)?.gameplay.runtime_utils.splash_already_shown;
                show.into_stack(s)
            },
        })?;
    }
    Ok(())
}

fn install_intl(state: &mut LuaState) -> LuaResult<()> {
    c_ns!(state, "C_Intl", {
        "ToLower" => |s| {
            let t = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            t.to_lowercase().into_stack(s)
        },
        "ToUpper" => |s| {
            let t = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            t.to_uppercase().into_stack(s)
        },
        "FoldCase" => |s| {
            let t = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            t.to_lowercase().into_stack(s)
        },
        "ToTitle" => |s| {
            let t = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let mut out = String::with_capacity(t.len());
            let mut cap = true;
            for c in t.chars() {
                if c.is_whitespace() {
                    cap = true;
                    out.push(c);
                } else if cap {
                    out.extend(c.to_uppercase());
                    cap = false;
                } else {
                    out.extend(c.to_lowercase());
                }
            }
            out.into_stack(s)
        },
        "Length" => |s| {
            let t = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            (t.chars().count() as u32).into_stack(s)
        },
        "FindBreaks" => |s| {
            let t = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let mut offsets: Vec<u32> = Vec::new();
            for (idx, c) in t.char_indices() {
                if c.is_whitespace() {
                    offsets.push((idx + 1) as u32);
                }
            }
            offsets.push((t.len() + 1) as u32);
            json_to_lua_value(s, serde_json::json!(offsets)).into_stack(s)
        },
        "FindStringMatches" => |s| {
            let text = Option::<String>::from_stack(s, 1)?.unwrap_or_default().to_lowercase();
            let pat = Option::<String>::from_stack(s, 2)?.unwrap_or_default().to_lowercase();
            let mut matches = Vec::new();
            if !pat.is_empty() {
                for (idx, _) in text.match_indices(&pat) {
                    matches.push((idx + 1) as u32);
                }
            }
            json_to_lua_value(s, serde_json::json!(matches)).into_stack(s)
        },
        "FormatCurrency" => |s| {
            let n = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0);
            let code = Option::<String>::from_stack(s, 2)?.unwrap_or_else(|| "USD".into());
            format!("{code} {n:.2}").into_stack(s)
        },
        "GetCurrencyFractionDigits" => |s| {
            let code = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let d: u32 = match code.as_str() {
                "JPY" | "KRW" => 0,
                _ => 2,
            };
            d.into_stack(s)
        },
        "GetCurrencyName" => |s| {
            let code = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            code.into_stack(s)
        },
        "ParseCurrency" => |s| {
            let text = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let digits: String = text
                .chars()
                .filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
                .collect();
            let val = digits.parse::<f64>().unwrap_or(0.0);
            lua_obj!(s, { "value" => val, "currencyCode" => "USD" }).into_stack(s)
        },
        "ParseNumber" => |s| {
            let text = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let cleaned: String = text.chars().filter(|&c| c != ',').collect();
            cleaned.trim().parse::<f64>().ok().into_stack(s)
        },
        "FormatDate" => |s| {
            let ts = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0) as i64;
            format!("{ts}").into_stack(s)
        },
        "FormatTime" => |s| {
            let ts = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0) as i64;
            let secs = ts.rem_euclid(86400);
            format!("{:02}:{:02}", secs / 3600, (secs % 3600) / 60).into_stack(s)
        },
        "FormatDateTime" => |s| {
            let ts = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0) as i64;
            format!("{ts}").into_stack(s)
        },
        "GetCharacterProperties" => |s| {
            let t = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let first = t.chars().next();
            lua_obj!(s, {
                "isLetter" => first.is_some_and(char::is_alphabetic),
                "isDigit" => first.is_some_and(char::is_numeric),
                "isWhitespace" => first.is_some_and(char::is_whitespace),
                "isUppercase" => first.is_some_and(char::is_uppercase),
                "isLowercase" => first.is_some_and(char::is_lowercase),
            })
            .into_stack(s)
        },
        "GetDisplayName" => |s| {
            let loc = sim(s)?.profile.locale.clone();
            loc.into_stack(s)
        },
        "GetSortKey" => |s| {
            let t = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            t.to_lowercase().into_stack(s)
        },
        "IsNormalized" => |s| true.into_stack(s),
        "Normalize" => |s| {
            let t = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            t.into_stack(s)
        },
        "SelectPlural" => |s| {
            let n = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0);
            let cat = if (n - 1.0).abs() < f64::EPSILON { "one" } else { "other" };
            cat.into_stack(s)
        },
        "TransformLocale" => |s| {
            let loc = sim(s)?.profile.locale.clone();
            loc.into_stack(s)
        },
        "Transliterate" => |s| {
            let t = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            t.into_stack(s)
        },
        "CreateLocaleContext" => |s| {
            let loc = Option::<String>::from_stack(s, 1)?
                .unwrap_or_else(|| sim(s).map_or_else(|_| "enUS".into(), |h| h.profile.locale.clone()));
            lua_obj!(s, { "locale" => loc }).into_stack(s)
        },
    })?;
    Ok(())
}

fn install_high_freq_globals(state: &mut LuaState) -> LuaResult<()> {
    for &(name, func) in c_methods! {
        "UnitClassFromGUID" => |s| {
            let guid = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let found = {
                let h = sim(s)?;
                h.world.units.values().find(|u| u.guid == guid).map(|u| {
                    let cid = crate::c_api::specialization::CLASS_FILES
                        .iter()
                        .position(|&t| t == u.class_file)
                        .map_or(0, |i| i as u32 + 1);
                    (u.class_file.clone(), cid)
                })
            };
            let Some((class_file, class_id)) = found else {
                return Ok(0);
            };
            (class_file.clone(), class_file, class_id).into_stack(s)
        },
        "UnitInAnyGroup" => |s| {
            let tok = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let in_grp = {
                let h = sim(s)?;
                let has_others = h.world.units.keys().any(|k| k.starts_with("party") || k.starts_with("raid"));
                has_others && (tok == "player" || tok.starts_with("party") || tok.starts_with("raid"))
            };
            in_grp.into_stack(s)
        },
        "UnitInSubgroup" => |s| {
            let tok = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let ok = tok == "player" || tok.starts_with("party") || tok.starts_with("raid");
            ok.into_stack(s)
        },
        "UnitIsRaidOfficer" => |s| {
            let tok = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let ok = {
                let h = sim(s)?;
                h.gameplay.group.everyone_assistant
                    || h.gameplay.group.assistants.contains(&tok)
                    || h.gameplay.group.leader.as_deref() == Some(tok.as_str())
            };
            ok.into_stack(s)
        },
        "UnitIsInMyGuild" => |s| {
            let tok = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let ok = {
                let h = sim(s)?;
                let in_guild = h.gameplay.guild.name.is_some();
                in_guild && (tok == "player" || h.gameplay.guild.members.iter().any(|m| m.name == tok))
            };
            ok.into_stack(s)
        },
        "UnitIsCorpse" => |s| {
            let tok = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let dead = sim(s)?.world.units.get(&tok).is_some_and(|u| u.health <= 0);
            dead.into_stack(s)
        },
        "UnitIsBossMob" => |s| {
            let tok = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let boss = tok.starts_with("boss");
            boss.into_stack(s)
        },
        "UnitIsMinion" => |s| false.into_stack(s),
        "UnitIsCharmed" => |s| false.into_stack(s),
        "UnitIsControlling" => |s| false.into_stack(s),
        "UnitIsPVPSanctuary" => |s| false.into_stack(s),
        "UnitIsQuestBoss" => |s| false.into_stack(s),
        "UnitIsLieutenant" => |s| false.into_stack(s),
        "UnitIsBattlePet" => |s| false.into_stack(s),
        "UnitIsBattlePetCompanion" => |s| false.into_stack(s),
        "UnitIsOtherPlayersPet" => |s| false.into_stack(s),
        "UnitIsOwnerOrControllerOfUnit" => |s| {
            let owner = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let unit = Option::<String>::from_stack(s, 2)?.unwrap_or_default();
            (owner == "player" && unit == "pet").into_stack(s)
        },
        "UnitIsPlayerControlledOrGroupMember" => |s| {
            let tok = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            (tok == "player" || tok == "pet" || tok.starts_with("party") || tok.starts_with("raid"))
                .into_stack(s)
        },
        "UnitHasPowerType" => |s| {
            let tok = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let ptype = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
            let has = sim(s)?
                .world
                .units
                .get(&tok)
                .is_some_and(|u| u32::from(u.power_type) == ptype);
            has.into_stack(s)
        },
        "UnitCreatureType" => |s| {
            let tok = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let exists = sim(s)?.world.units.contains_key(&tok);
            if exists {
                "Humanoid".into_stack(s)
            } else {
                Ok(0)
            }
        },
        "UnitCreatureFamily" => |_| Ok(0),
        "UnitInBattleground" => |_| Ok(0),
        "UnitChromieTimeID" => |s| 0_u32.into_stack(s),
        "UnitDefenseSkill" => |s| (0_u32, 0_u32).into_stack(s),
        "UnitHPPerStamina" => |s| 20_u32.into_stack(s),
        "GetUnitHealthModifier" => |s| 1.0_f64.into_stack(s),
        "GetUnitPowerModifier" => |s| 1.0_f64.into_stack(s),
        "GetSpellCritChanceFromStat" => |s| 5.0_f64.into_stack(s),
        "UnitCastingDuration" => |s| {
            let tok = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let cast = (tok == "player")
                .then(|| sim(s).ok()?.gameplay.cast.clone())
                .flatten();
            let Some(c) = cast else {
                return Ok(0);
            };
            let dur = (c.end_time - c.start_time).max(0.0);
            crate::c_api::duration::push_cooldown(s, c.start_time, dur, 1.0, false)
        },
        "UnitChannelDuration" => |s| {
            let tok = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let cast = (tok == "player")
                .then(|| sim(s).ok()?.gameplay.channel.clone())
                .flatten();
            let Some(c) = cast else {
                return Ok(0);
            };
            let dur = (c.end_time - c.start_time).max(0.0);
            crate::c_api::duration::push_cooldown(s, c.start_time, dur, 1.0, false)
        },
        "GetSpecializationInfoForSpecID" => |s| {
            let spec_id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let info = match sim(s)?.data_provider.specializations() {
                crate::DataLookup::Found { value, .. } => {
                    value.iter().find(|sp| sp.id == spec_id).cloned()
                }
                _ => None,
            };
            let Some(sp) = info else {
                return Ok(0);
            };
            let name = crate::lua_api::methods::create_string(s, &sp.name);
            let desc = crate::lua_api::methods::create_string(s, &sp.description);
            let role_str = match sp.role {
                0 => "TANK",
                1 => "HEALER",
                _ => "DAMAGER",
            };
            let role = crate::lua_api::methods::create_string(s, role_str);
            lua_values!(s, sp.id, name, desc, sp.icon, role)
        },
        "GetSpecializationNameForSpecID" => |s| {
            let spec_id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let name = match sim(s)?.data_provider.specializations() {
                crate::DataLookup::Found { value, .. } => value
                    .iter()
                    .find(|sp| sp.id == spec_id)
                    .map(|sp| sp.name.clone()),
                _ => None,
            };
            name.into_stack(s)
        },
        "CancelTrade" => |s| {
            sim_mut(s)?.gameplay.trade_partner = None;
            crate::lua_api::frame::event(s, "TRADE_CLOSED", &[])?;
            Ok(0)
        },
        "CancelLogout" => |_| Ok(0),
    } {
        state.register_function(name, func)?;
    }
    Ok(())
}

#[derive(Clone, Default)]
struct NumericRuleBreakpoint {
    threshold: f64,
    format: String,
    divisor: Option<f64>,
}

#[derive(Clone, Default)]
struct NumericRuleFormatter {
    rules: Vec<NumericRuleBreakpoint>,
}

fn parse_numeric_rule(state: &mut LuaState, val: Val) -> Option<NumericRuleBreakpoint> {
    let Val::Table(t_ref) = val else {
        return None;
    };
    let threshold =
        crate::lua_api::methods::table_get_static(state, Val::Table(t_ref), "threshold")
            .as_number()
            .unwrap_or(0.0);
    let fmt_val = crate::lua_api::methods::table_get_static(state, Val::Table(t_ref), "format");
    let format = val_to_string(state, fmt_val).unwrap_or_else(|| "%s".to_owned());
    let divisor = crate::lua_api::methods::table_get_static(state, Val::Table(t_ref), "divisor")
        .as_number()
        .filter(|d| *d != 0.0);
    Some(NumericRuleBreakpoint {
        threshold,
        format,
        divisor,
    })
}

fn rule_formatter_mut(state: &mut LuaState) -> LuaResult<&mut NumericRuleFormatter> {
    let Val::Userdata(id) = stack_val(state, 1) else {
        return Err(lychee_lua_vm::runtime_error(
            "expected NumericRuleFormatter",
        ));
    };
    state
        .gc
        .userdata
        .get_mut(id)
        .and_then(|u| u.downcast_mut::<NumericRuleFormatter>())
        .ok_or_else(|| lychee_lua_vm::runtime_error("expected NumericRuleFormatter"))
}

fn push_numeric_rule_formatter(
    state: &mut LuaState,
    object: NumericRuleFormatter,
) -> LuaResult<u32> {
    use crate::bridge::table_set_rust_fn_static;
    use crate::lua_api::methods::{
        call_function_state, create_string, table_get, table_set_static,
    };
    use lychee_lua_vm::vm::value::Userdata;

    let metatable = lychee_lua_vm::stdlib::new_metatable(state, "NumericRuleFormatter")?;
    if table_get(state, Val::Table(metatable), "__index") == Val::Nil {
        table_set_static(
            state,
            Val::Table(metatable),
            "__index",
            Val::Table(metatable),
        );
        for &(name, method) in c_methods! {
            "SetBreakpoints" => |s| {
                let mut parsed = Vec::new();
                if let Val::Table(tbl) = stack_val(s, 2) {
                    let len = s
                        .gc
                        .tables
                        .get(tbl)
                        .map_or(0, |t| t.len(&s.gc.string_arena));
                    for i in 1..=len {
                        if let Some(v) = s.gc.tables.get(tbl).map(|t| t.get_int(i as i64))
                            && let Some(rule) = parse_numeric_rule(s, v)
                        {
                            parsed.push(rule);
                        }
                    }
                }
                parsed.sort_by(|a, b| b.threshold.total_cmp(&a.threshold));
                rule_formatter_mut(s)?.rules = parsed;
                Ok(0)
            },
            "AddBreakpoint" => |s| {
                if let Some(rule) = parse_numeric_rule(s, stack_val(s, 2)) {
                    let fmt = rule_formatter_mut(s)?;
                    fmt.rules.push(rule);
                    fmt.rules
                        .sort_by(|a, b| b.threshold.total_cmp(&a.threshold));
                }
                Ok(0)
            },
            "ClearBreakpoints" => |s| {
                rule_formatter_mut(s)?.rules.clear();
                Ok(0)
            },
            "ResetBreakpoints" => |s| {
                rule_formatter_mut(s)?.rules.clear();
                Ok(0)
            },
            "GetBreakpoints" => |s| {
                let rows: Vec<serde_json::Value> = {
                    let Val::Userdata(id) = stack_val(s, 1) else {
                        return Err(lychee_lua_vm::runtime_error("expected NumericRuleFormatter"));
                    };
                    let fmt = s
                        .gc
                        .userdata
                        .get(id)
                        .and_then(|u| u.downcast_ref::<NumericRuleFormatter>())
                        .ok_or_else(|| lychee_lua_vm::runtime_error("expected NumericRuleFormatter"))?;
                    fmt.rules
                        .iter()
                        .map(|r| {
                            serde_json::json!({
                                "threshold": r.threshold,
                                "format": r.format,
                                "divisor": r.divisor,
                            })
                        })
                        .collect()
                };
                json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
            },
            "Copy" => |s| {
                let cloned = {
                    let Val::Userdata(id) = stack_val(s, 1) else {
                        return Err(lychee_lua_vm::runtime_error("expected NumericRuleFormatter"));
                    };
                    s.gc.userdata
                        .get(id)
                        .and_then(|u| u.downcast_ref::<NumericRuleFormatter>())
                        .ok_or_else(|| lychee_lua_vm::runtime_error("expected NumericRuleFormatter"))?
                        .clone()
                };
                push_numeric_rule_formatter(s, cloned)
            },
            "FormatNumber" => |s| {
                let raw = lychee_lua_vm::table_security::unwrap_secret(s, stack_val(s, 2))?;
                let num = raw.as_number().unwrap_or(0.0);
                let matched = {
                    let Val::Userdata(id) = stack_val(s, 1) else {
                        return Err(lychee_lua_vm::runtime_error("expected NumericRuleFormatter"));
                    };
                    let fmt = s
                        .gc
                        .userdata
                        .get(id)
                        .and_then(|u| u.downcast_ref::<NumericRuleFormatter>())
                        .ok_or_else(|| lychee_lua_vm::runtime_error("expected NumericRuleFormatter"))?;
                    fmt.rules
                        .iter()
                        .find(|r| num >= r.threshold)
                        .or_else(|| fmt.rules.last())
                        .cloned()
                };
                if let Some(rule) = matched {
                    let scaled = rule.divisor.map_or(num, |d| num / d);
                    let str_tbl = s.get_global_val("string");
                    let fmt_fn = table_get(s, str_tbl, "format");
                    if matches!(fmt_fn, Val::Function(_)) {
                        let fmt_str = create_string(s, &rule.format);
                        if let Ok(res) = call_function_state(s, fmt_fn, &[fmt_str, Val::Num(scaled)]) {
                            return res.into_stack(s);
                        }
                    }
                    return format!("{scaled:.1}").into_stack(s);
                }
                format!("{num}").into_stack(s)
            },
        } {
            table_set_rust_fn_static(state, metatable, name, method)?;
        }
    }
    let ud = state
        .gc
        .alloc_userdata(Userdata::with_metatable(Box::new(object), metatable));
    lua_values!(state, Val::Userdata(ud))
}

fn create_numeric_rule_formatter(state: &mut LuaState) -> LuaResult<u32> {
    push_numeric_rule_formatter(state, NumericRuleFormatter::default())
}
