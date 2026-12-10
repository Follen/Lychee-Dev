// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/locale_info.rs, GPL-3.0-only).
use super::*;
// Locale ID is the one-based index in the client table.
const LOCALES: &[(&str, &str, &str)] = &[
    ("enUS", "English (US)", "English (US)"),
    ("enGB", "English (UK)", "English (UK)"),
    ("frFR", "French", "Français"),
    ("deDE", "German", "Deutsch"),
    ("esES", "Spanish (Spain)", "Español (EU)"),
    ("esMX", "Spanish (Latin America)", "Español (AL)"),
    ("itIT", "Italian", "Italiano"),
    ("ptBR", "Portuguese (Brazil)", "Português (Brasil)"),
    ("ruRU", "Russian", "Русский"),
    ("koKR", "Korean", "한국어"),
    ("zhCN", "Chinese (Simplified)", "简体中文"),
    ("zhTW", "Chinese (Traditional)", "繁體中文"),
];

pub fn get_available_locale_info(state: &mut LuaState) -> LuaResult<u32> {
    let list = create_table(state);
    for (idx, &(name, english, display)) in LOCALES.iter().enumerate() {
        let entry = create_table_with_capacity(state, 4);
        table_set(state, entry, "localeId", Val::Num((idx + 1) as f64));
        let locale_name = create_string(state, name);
        table_set(state, entry, "localeName", locale_name);
        let english_name = create_string(state, english);
        table_set(state, entry, "englishName", english_name);
        let display_name = create_string(state, display);
        table_set(state, entry, "displayName", display_name);
        crate::c_api::set_table_array(state, list, (idx + 1) as i64, entry);
    }
    state.push(list);
    Ok(1)
}
fn get_available_locales(state: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let _ignore_restrictions = Option::<bool>::from_stack(state, 1)?.unwrap_or(false);
    for &(locale, _, _) in LOCALES {
        let name = create_string(state, locale);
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
