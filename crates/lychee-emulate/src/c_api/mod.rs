use crate::{RuntimeProfile, bridge::table_set_rust_fn_static, lua_api::ensure_namespace};
use lychee_lua_vm::{Lua, LuaApiMut, LuaResult, RustFn, vm::state::LuaState};
mod abbreviated_number_formatter;
mod activities;
mod addons;
mod adventure;
mod artifact;
mod aura_container_util;
mod bank;
mod battle_net;
mod calendar;
mod character_services;
mod chat_type;
mod class_talents;
mod click_bindings;
mod client_scene;
mod club;
mod club_finder;
mod color;
mod combat_audio;
pub(crate) mod combat_log;
mod combat_text;
mod container;
mod cooldown_viewer;
mod covenant;
mod cursor;
pub(crate) mod curve;
mod cvar;
mod damage_meter;
mod date_time;
mod death_recap;
mod delves;
mod discord;
pub(crate) mod duration;
mod duration_text_binding;
mod dye_color;
mod encounter_journal;
mod engraving;
mod equipment_set;
mod friend_list;
mod game_rules;
pub(crate) mod gameplay;
mod group_finder;
mod guild_bank;
mod housing;
mod housing_catalog;
mod instance_timers;
mod intl;
pub(crate) mod item;
mod key_bindings;
mod legacy;
mod lobby;
mod log;
mod macros;
mod major_factions;
pub(crate) mod map;
mod nameplate_manager;
pub(crate) mod on_update;
mod paper_doll;
mod perks_activities;
mod pet_journal;
mod ping;
mod player_interaction_manager;
mod product_choice;
pub(crate) mod quest;
mod recent_allies;
mod reputation;
pub(crate) mod roleset;
mod scenario;
mod seconds_formatter;
mod secrets;
mod skill_info;
pub(crate) mod social;
mod social_queue;
mod social_restrictions;
mod social_services;
pub(crate) mod specialization;
pub(crate) mod spell;
mod stable;
pub(crate) mod string_encoding;
mod swing_timer;
mod system;
mod taxi;
pub(crate) mod timer;
mod tooltip_info;
mod toy_box_info;
mod transmog_collection;
mod transmog_sets;
mod tts;
pub(crate) mod ui;
mod ui_file_asset;
mod ui_widget_manager;
pub(crate) mod unit_auras;
mod unit_power_bars;
mod voice;
mod weapon_enchants;
mod weekly_rewards;
mod world_loot;
mod wow_token;
mod zone_ability;

pub(crate) fn set_table_array(
    state: &mut LuaState,
    table: lychee_lua_vm::Val,
    index: i64,
    value: lychee_lua_vm::Val,
) {
    if let lychee_lua_vm::Val::Table(array) = table {
        crate::lua_api::methods::table_set_num(state, array, index as f64, value);
    }
}
pub(crate) fn register_namespace(
    state: &mut LuaState,
    namespace: &str,
    methods: &[(&'static str, RustFn)],
) -> LuaResult<()> {
    let table = ensure_namespace(state, namespace)?;
    for &(name, native) in methods {
        table_set_rust_fn_static(state, table, name, native)?;
        crate::lua_api::stub_api::bind(state, namespace, name)?;
    }
    Ok(())
}
pub(crate) fn install(lua: &mut Lua, profile: &RuntimeProfile) -> LuaResult<()> {
    crate::lua_api::stub_api::install(lua)?;
    let state = lua.state_mut();
    curve::register(state)?;
    timer::install(state)?;
    date_time::register(state)?;
    string_encoding::register_c_string_util(state)?;
    if profile.caps.c_intl_public {
        intl::install(state)?;
    }
    if profile.source_family == crate::SourceFamily::Forever
        || crate::lua_api::sim(state)?
            .catalog
            .namespaces
            .contains_key("C_SwingTimer")
    {
        swing_timer::install(state)?;
    }
    if profile.source_family == crate::SourceFamily::Mainline {
        aura_container_util::install(state)?;
        duration::install(state)?;
        log::install(state)?;
        death_recap::install(state)?;
        click_bindings::install(state)?;
        cooldown_viewer::install(state)?;
        nameplate_manager::install(state)?;
        key_bindings::install(state)?;
        combat_text::install(state)?;
        toy_box_info::install(state)?;
        player_interaction_manager::install(state)?;
        cursor::install(state)?;
        ui_file_asset::install(state)?;
    }
    system::install(state)?;
    battle_net::install(state)?;
    friend_list::install(state)?;
    club::install(state)?;
    perks_activities::install(state)?;
    weekly_rewards::install(state)?;
    scenario::install(state)?;
    delves::install(state)?;
    damage_meter::install(state)?;
    group_finder::install(state)?;
    combat_log::install(state)?;
    instance_timers::install(state)?;
    if crate::lua_api::sim(state)?
        .profile
        .source_family
        .is_mainline_family()
    {
        artifact::install(state)?;
    }
    weapon_enchants::install(state)?;
    wow_token::install(state)?;
    world_loot::install(state)?;
    taxi::install(state)?;
    social_restrictions::install(state)?;
    social_services::install(state)?;
    secrets::install(state)?;
    major_factions::install(state)?;
    recent_allies::install(state)?;
    social_queue::install(state)?;
    reputation::install(state)?;
    ping::install(state)?;
    equipment_set::install(state)?;
    transmog_collection::install(state)?;
    transmog_sets::install(state)?;
    calendar::install(state)?;
    client_scene::install(state)?;
    lobby::install(state)?;
    legacy::install(state)?;
    adventure::install(state)?;
    covenant::install(state)?;
    pet_journal::install(state)?;
    stable::install(state)?;
    encounter_journal::install(state)?;
    class_talents::install(state)?;
    specialization::install(state)?;
    engraving::install(state)?;
    chat_type::install(state)?;
    macros::install(state)?;
    container::install(state)?;
    combat_audio::install(state)?;
    unit_power_bars::install(state)?;
    paper_doll::install(state)?;
    bank::install(state)?;
    discord::install(state)?;
    voice::install(state)?;
    guild_bank::install(state)?;
    housing::install(state)?;
    roleset::install(state)?;
    tts::install(state)?;
    skill_info::install(state)?;
    club_finder::install(state)?;
    product_choice::install(state)?;
    abbreviated_number_formatter::register(state)?;
    seconds_formatter::install(state)?;
    character_services::install(state)?;
    ui_widget_manager::install(state)?;
    zone_ability::install(state)?;
    activities::install(state)?;
    addons::install(state)?;
    color::install(state)?;
    cvar::install(state)?;
    game_rules::install(state)?;
    item::install(state)?;
    map::install(state)?;
    quest::install(state)?;
    social::install(state)?;
    spell::install(state)?;
    tooltip_info::install(state)?;
    ui::install(state)?;
    unit_auras::install(state)?;
    Ok(())
}
