mod account_info;
mod account_store;
mod achievement_telemetry;
mod allied_races;
mod anima_diversion;
mod ardenweald_gardening;
mod arrow_callout_manager;
mod artifact_relic_forge_ui;
mod azerite_empowered_item;
mod azerite_essence;
mod barber_shop;
mod black_market;
mod blizz_con2026;
mod browser;
mod cinematic_list;
mod combat_log_internal;
mod configuration_warnings;
mod covenant_preview;
mod debug;
mod district_utils;
mod encounter_events;
mod encounter_warnings;
mod event_toast_manager;
mod flyout;
mod generic_widget_display;
mod guild;
mod heirloom_info;
mod house_exterior;
mod housing_blueprint;
mod housing_customize_mode;
mod housing_expert_mode;
mod housing_inspect_mode;
mod housing_neighborhood;
mod instance_leaver;
mod item_interaction;
mod legendary_crafting;
mod level_link;
mod limited_input;
mod login;
mod loot_frame;
mod lore_text;
mod mac_options;
mod name_util;
mod neighborhood_initiative;
mod perks_program;
mod quest_choice;
mod quest_hub;
mod realm_list;
mod reincarnation;
mod remix_artifact_ui;
mod report_system;
mod scrapping_machine_ui;
mod social_contract_glue;
mod spectating_ui;
mod spell_diminish;
mod talking_head;
mod timerunning_ui;
mod trade_info;
mod trainer;
mod trophy;
mod warband_scene;
mod weather;
mod wow_token_ui;
use crate::{
    RuntimeProfile, SourceFamily, bridge::table_set_rust_fn_static, lua_api::ensure_namespace,
};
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
pub(crate) mod cooldown_viewer;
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

pub(crate) mod auction_house;
mod behavioral_messaging;
mod character_creation;
mod chromie_time;
mod contribution_collector;
mod creature_info;
mod heirloom;
mod invasion_info;
mod islands_queue;
mod item_upgrade;
mod loot;
mod loot_journal;
mod new_items;
mod prof_specs;
mod raid_locks;
pub(crate) mod secure_transfer;
mod shared_character_services;
mod social_friends;
mod soulbinds;
mod tutorial;
pub(crate) mod video_options;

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
    secure_transfer::install_inbox(state)?;
    if profile.source_family.is_mainline_family() {
        behavioral_messaging::install(state)?;
        chromie_time::install(state)?;
        loot::install(state)?;
        loot_journal::install(state)?;
        raid_locks::install(state)?;
        invasion_info::install(state)?;
        islands_queue::install(state)?;
        contribution_collector::install(state)?;
        character_creation::install(state)?;
        video_options::install(state)?;
        secure_transfer::install(state)?;
        prof_specs::install(state)?;
        allied_races::install(state)?;
        anima_diversion::install(state)?;
        ardenweald_gardening::install(state)?;
        arrow_callout_manager::install(state)?;
        artifact_relic_forge_ui::install(state)?;
        azerite_empowered_item::install(state)?;
        azerite_essence::install(state)?;
        browser::install(state)?;
        covenant_preview::install(state)?;
        encounter_events::install(state)?;
        encounter_warnings::install(state)?;
        event_toast_manager::install(state)?;
        generic_widget_display::install(state)?;
        heirloom_info::install(state)?;
        house_exterior::install(state)?;
        housing_blueprint::install(state)?;
        housing_customize_mode::install(state)?;
        housing_expert_mode::install(state)?;
        housing_inspect_mode::install(state)?;
        housing_neighborhood::install(state)?;
        instance_leaver::install(state)?;
        item_interaction::install(state)?;
        legendary_crafting::install(state)?;
        level_link::install(state)?;
        limited_input::install(state)?;
        lore_text::install(state)?;
        neighborhood_initiative::install(state)?;
        perks_program::install(state)?;
        quest_hub::install(state)?;
        remix_artifact_ui::install(state)?;
        scrapping_machine_ui::install(state)?;
        spectating_ui::install(state)?;
        spell_diminish::install(state)?;
        warband_scene::install(state)?;
    }
    soulbinds::install(state)?;
    social_friends::install(state)?;
    tutorial::install(state)?;
    auction_house::install(state)?;
    new_items::install(state)?;
    creature_info::install(state)?;
    heirloom::install(state)?;
    item_upgrade::install(state)?;
    if profile.source_family == crate::SourceFamily::Mainline {
        shared_character_services::install(state)?;
    }
    account_store::install(state)?;
    guild::install(state)?;
    trade_info::install(state)?;
    report_system::install(state)?;
    if profile.source_family != SourceFamily::WrathTitan {
        achievement_telemetry::install(state)?;
        configuration_warnings::install(state)?;
        social_contract_glue::install(state)?;
        mac_options::install(state)?;
    }
    if matches!(
        profile.source_family,
        SourceFamily::Mainline
            | SourceFamily::Forever
            | SourceFamily::Mists
            | SourceFamily::WrathTitan
    ) {
        barber_shop::install(state)?;
    }
    if matches!(
        profile.source_family,
        SourceFamily::Mainline | SourceFamily::Forever | SourceFamily::Mists
    ) {
        black_market::install(state)?;
    }
    if profile.source_family == SourceFamily::Forever {
        blizz_con2026::install(state)?;
        combat_log_internal::install(state)?;
        district_utils::install(state)?;
        flyout::install(state)?;
        loot_frame::install(state)?;
        name_util::install(state)?;
        realm_list::install(state)?;
        reincarnation::install(state)?;
        timerunning_ui::install(state)?;
        trainer::install(state)?;
    }
    if profile.source_family != SourceFamily::Mainline {
        debug::install(state)?;
    }
    login::install(state)?;
    if profile.source_family == SourceFamily::Forever
        || (profile.source_family == SourceFamily::Mainline && profile.interface_version >= 120_105)
    {
        account_info::install(state)?;
        weather::install(state)?;
    }
    if profile.source_family == SourceFamily::Mists {
        quest_choice::install(state)?;
    }
    if profile.source_family == SourceFamily::Mainline {
        trophy::install(state)?;
        cinematic_list::install(state)?;
        talking_head::install(state)?;
    }
    if profile.source_family == SourceFamily::Forever
        || matches!(
            profile.channel,
            lychee_core::ChannelId::Ptr | lychee_core::ChannelId::Ptr2
        )
    {
        wow_token_ui::install(state)?;
    }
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
