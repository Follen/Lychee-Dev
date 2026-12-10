// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/player_languages.rs, lua_api/game_data.rs, GPL-3.0-only).
use super::*;
pub const RACE_DATA: &[(&str, &str, &str)] = &[
    ("Human", "Human", "Alliance"),
    ("Orc", "Orc", "Horde"),
    ("Dwarf", "Dwarf", "Alliance"),
    ("Night Elf", "NightElf", "Alliance"),
    ("Undead", "Scourge", "Horde"),
    ("Tauren", "Tauren", "Horde"),
    ("Gnome", "Gnome", "Alliance"),
    ("Troll", "Troll", "Horde"),
    ("Blood Elf", "BloodElf", "Horde"),
    ("Draenei", "Draenei", "Alliance"),
    ("Worgen", "Worgen", "Alliance"),
    ("Goblin", "Goblin", "Horde"),
    ("Pandaren", "Pandaren", "Neutral"),
    ("Dracthyr", "Dracthyr", "Neutral"),
    ("Earthen", "Earthen", "Neutral"),
];
#[derive(Clone, Copy, PartialEq)]
struct Language {
    name: &'static str,
    id: i32,
}

const COMMON: Language = Language {
    name: "Common",
    id: 7,
};
const ORCISH: Language = Language {
    name: "Orcish",
    id: 1,
};
const RACIAL_LANGUAGES: &[Option<Language>] = &[
    None,
    None,
    Some(Language {
        name: "Dwarvish",
        id: 6,
    }),
    Some(Language {
        name: "Darnassian",
        id: 2,
    }),
    Some(Language {
        name: "Gutterspeak",
        id: 33,
    }),
    Some(Language {
        name: "Taurahe",
        id: 3,
    }),
    Some(Language {
        name: "Gnomish",
        id: 13,
    }),
    Some(Language {
        name: "Troll",
        id: 14,
    }),
    Some(Language {
        name: "Thalassian",
        id: 10,
    }),
    Some(Language {
        name: "Draenei",
        id: 35,
    }),
    Some(Language {
        name: "Worgen",
        id: 37,
    }),
    Some(Language {
        name: "Goblin",
        id: 40,
    }),
    Some(Language {
        name: "Pandaren",
        id: 42,
    }),
    Some(Language {
        name: "Draconic",
        id: 11,
    }),
    Some(Language {
        name: "Earthen",
        id: 84,
    }),
];

fn player_languages(state: &mut LuaState) -> LuaResult<Option<(Language, Option<Language>)>> {
    let sim = borrow_state(state)?;
    let Some((_, _, faction)) = RACE_DATA.get(sim.gameplay.player_race_index) else {
        return Ok(None);
    };
    let racial = RACIAL_LANGUAGES
        .get(sim.gameplay.player_race_index)
        .copied()
        .flatten();
    let default = match *faction {
        "Alliance" => COMMON,
        "Horde" => ORCISH,
        "Neutral" => match racial {
            Some(language) => language,
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    let alternative = racial.filter(|language| *language != default);
    Ok(Some((default, alternative)))
}

fn push_language(state: &mut LuaState, language: Language) {
    let name = create_string(state, language.name);
    state.push(name);
    state.push(Val::Num(language.id as f64));
}

fn get_default_language(state: &mut LuaState) -> LuaResult<u32> {
    if let Some((language, _)) = player_languages(state)? {
        push_language(state, language);
        return Ok(2);
    }
    Ok(0)
}

fn get_alternative_default_language(state: &mut LuaState) -> LuaResult<u32> {
    if let Some((_, Some(language))) = player_languages(state)? {
        push_language(state, language);
        return Ok(2);
    }
    Ok(0)
}

fn get_num_languages(state: &mut LuaState) -> LuaResult<u32> {
    let count = player_languages(state)?
        .map_or(0, |(_, alternative)| 1 + usize::from(alternative.is_some()));
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn get_language_by_index(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    let language = match (player_languages(state)?, index) {
        (Some((language, _)), 1) => Some(language),
        (Some((_, Some(language))), 2) => Some(language),
        _ => None,
    };
    if let Some(language) = language {
        push_language(state, language);
        return Ok(2);
    }
    state.push(Val::Nil);
    state.push(Val::Nil);
    Ok(2)
}
fn unit_race(s: &mut LuaState) -> LuaResult<u32> {
    let token = String::from_stack(s, 1)?;
    let sim = borrow_state(s)?;
    let Some(player) = sim.world.units.get("player") else {
        return Ok(0);
    };
    if !sim
        .world
        .units
        .get(&token)
        .is_some_and(|unit| unit.guid == player.guid)
    {
        return Ok(0);
    }
    let index = sim.gameplay.player_race_index;
    let Some(&(display, file, _)) = RACE_DATA.get(index) else {
        return Ok(0);
    };
    let ids = [1u32, 2, 3, 4, 5, 6, 7, 8, 10, 11, 22, 9, 24, 52, 84];
    let name = match sim
        .data_provider
        .global_string(&format!("RACE_{}", file.to_ascii_uppercase()))
    {
        DataLookup::Found { value, .. } => value.to_string(),
        _ => display.into(),
    };
    drop(sim);
    (name, file, ids[index]).into_stack(s)
}
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    for (name, f) in [
        ("UnitRace", unit_race as RustFn),
        ("GetDefaultLanguage", get_default_language),
        (
            "GetAlternativeDefaultLanguage",
            get_alternative_default_language,
        ),
        ("GetNumLanguages", get_num_languages),
        ("GetLanguageByIndex", get_language_by_index),
    ] {
        lua.register_function(name, f)?;
    }
    Ok(())
}
pub(super) fn can_speak(s: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(s, 1)?;
    let speaks = player_languages(s)?
        .is_some_and(|(default, other)| default.id == id || other.is_some_and(|l| l.id == id));
    speaks.into_stack(s)
}
