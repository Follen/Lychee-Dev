// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/locale_info.rs, GPL-3.0-only).
use super::*;
struct LocaleInfo {
    locale_id: i32,
    locale_name: &'static str,
    english_name: &'static str,
    display_name: &'static str,
}

const LOCALE_INFO_ENTRY_HASH_FIELDS: usize = 4;

const LOCALES: &[LocaleInfo] = &[
    LocaleInfo {
        locale_id: 1,
        locale_name: "enUS",
        english_name: "English (US)",
        display_name: "English (US)",
    },
    LocaleInfo {
        locale_id: 2,
        locale_name: "enGB",
        english_name: "English (UK)",
        display_name: "English (UK)",
    },
    LocaleInfo {
        locale_id: 3,
        locale_name: "frFR",
        english_name: "French",
        display_name: "Français",
    },
    LocaleInfo {
        locale_id: 4,
        locale_name: "deDE",
        english_name: "German",
        display_name: "Deutsch",
    },
    LocaleInfo {
        locale_id: 5,
        locale_name: "esES",
        english_name: "Spanish (Spain)",
        display_name: "Español (EU)",
    },
    LocaleInfo {
        locale_id: 6,
        locale_name: "esMX",
        english_name: "Spanish (Latin America)",
        display_name: "Español (AL)",
    },
    LocaleInfo {
        locale_id: 7,
        locale_name: "itIT",
        english_name: "Italian",
        display_name: "Italiano",
    },
    LocaleInfo {
        locale_id: 8,
        locale_name: "ptBR",
        english_name: "Portuguese (Brazil)",
        display_name: "Português (Brasil)",
    },
    LocaleInfo {
        locale_id: 9,
        locale_name: "ruRU",
        english_name: "Russian",
        display_name: "Русский",
    },
    LocaleInfo {
        locale_id: 10,
        locale_name: "koKR",
        english_name: "Korean",
        display_name: "한국어",
    },
    LocaleInfo {
        locale_id: 11,
        locale_name: "zhCN",
        english_name: "Chinese (Simplified)",
        display_name: "简体中文",
    },
    LocaleInfo {
        locale_id: 12,
        locale_name: "zhTW",
        english_name: "Chinese (Traditional)",
        display_name: "繁體中文",
    },
];

pub fn get_available_locale_info(state: &mut LuaState) -> LuaResult<u32> {
    let list = create_table(state);
    for (idx, locale) in LOCALES.iter().enumerate() {
        let entry = create_table_with_capacity(state, LOCALE_INFO_ENTRY_HASH_FIELDS);
        table_set(state, entry, "localeId", Val::Num(locale.locale_id as f64));
        let locale_name = create_string(state, locale.locale_name);
        table_set(state, entry, "localeName", locale_name);
        let english_name = create_string(state, locale.english_name);
        table_set(state, entry, "englishName", english_name);
        let display_name = create_string(state, locale.display_name);
        table_set(state, entry, "displayName", display_name);
        crate::c_api::set_table_array(state, list, (idx + 1) as i64, entry);
    }
    state.push(list);
    Ok(1)
}
fn get_available_locales(state: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let _ignore_restrictions = Option::<bool>::from_stack(state, 1)?.unwrap_or(false);
    for locale in LOCALES {
        let name = create_string(state, locale.locale_name);
        state.push(name);
    }
    Ok(LOCALES.len() as u32)
}
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("GetAvailableLocaleInfo", get_available_locale_info)?;
    if sim(lua.state_mut())?
        .profile
        .source_family
        .is_mainline_family()
    {
        lua.register_function("GetAvailableLocales", get_available_locales)?;
    }
    Ok(())
}
