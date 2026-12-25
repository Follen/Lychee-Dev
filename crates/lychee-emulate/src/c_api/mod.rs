#[macro_use]
mod bindings;
mod account_info;
mod account_store;
mod achievement_telemetry;
mod allied_races;
mod anima_diversion;
mod ardenweald_gardening;
mod arrow_callout_manager;
mod azerite_empowered_item;
mod azerite_essence;
mod barber_shop;
mod black_market;
mod blizz_con2026;
mod character_misc;
mod cinematic_list;
mod combat_misc;
mod configuration_warnings;
mod district_utils;
mod encounter_events;
mod encounter_warnings;
mod event_toast_manager;
mod flyout;
mod generic_widget_display;
mod heirloom_info;
mod housing_blueprint;
mod housing_expert_mode;
mod housing_inspect_mode;
mod housing_neighborhood;
mod inventory_misc;
mod item_interaction;
mod legendary_crafting;
mod login;
mod lore_text;
mod mac_options;
mod perks_program;
mod quest_choice;
mod reincarnation;
mod remix_artifact_ui;
mod report_system;
mod scrapping_machine_ui;
mod social_misc;
mod talking_head;
mod trade_info;
mod trainer;
mod trophy;
mod ui_misc;
mod warband_scene;
mod weather;
mod world_misc;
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
mod club;
mod club_finder;
mod color;
mod combat_audio;
pub(crate) mod combat_log;
mod container;
pub(crate) mod cooldown_viewer;
mod covenant;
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
mod legacy;
mod lobby;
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
mod taxi;
pub(crate) mod timer;
mod tooltip_info;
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
mod loot_journal;
mod prof_specs;
mod raid_locks;
pub(crate) mod secure_transfer;
mod shared_character_services;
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
type NativeMethod = (&'static str, RustFn);

/// Profile-selected declarations shared by independent public and secure tables.
#[derive(Default)]
struct PendingNamespaces(
    std::collections::BTreeMap<&'static str, std::borrow::Cow<'static, [NativeMethod]>>,
);

fn declarations(state: &mut LuaState) -> LuaResult<&mut PendingNamespaces> {
    let lychee_lua_vm::Val::Userdata(handle) =
        crate::lua_api::methods::registry_get(state, "api.pending")
    else {
        return Err(lychee_lua_vm::runtime_error(
            "missing namespace declarations",
        ));
    };
    state
        .gc
        .userdata
        .get_mut(handle)
        .and_then(|u| u.downcast_mut::<PendingNamespaces>())
        .ok_or_else(|| lychee_lua_vm::runtime_error("invalid namespace declarations"))
}

pub(crate) fn pending_methods(
    state: &mut LuaState,
    value: lychee_lua_vm::Val,
) -> Option<std::borrow::Cow<'static, [NativeMethod]>> {
    let lychee_lua_vm::Val::Table(table) = value else {
        return None;
    };
    let name = state.gc.tables.get(table)?.deferred_fields_name()?;
    declarations(state).ok()?.0.get(name).cloned()
}

fn materialize(
    state: &mut LuaState,
    table: lychee_lua_vm::vm::gc::arena::GcRef<lychee_lua_vm::vm::table::Table>,
    name: &'static str,
) -> LuaResult<()> {
    let methods = declarations(state)?
        .0
        .get(name)
        .cloned()
        .ok_or_else(|| lychee_lua_vm::runtime_error("missing native methods"))?;
    for &(method, native) in methods.iter() {
        table_set_rust_fn_static(state, table, method, native)?;
        crate::lua_api::stub_api::bind(state, lychee_lua_vm::Val::Table(table), name, method)?;
    }
    Ok(())
}

pub(crate) fn register_namespace(
    state: &mut LuaState,
    namespace: &'static str,
    methods: &'static [NativeMethod],
) -> LuaResult<()> {
    use crate::lua_api::methods::{table_get_static, table_set_static};
    use lychee_lua_vm::{Val, vm::table::Table};
    if namespace.starts_with("C_") {
        let global = Val::Table(state.global);
        let entry = table_get_static(state, global, namespace);
        let deferred = match entry {
            Val::Nil => {
                let mut shell = Table::new();
                shell.defer_fields(namespace, materialize);
                let shell = state.gc.alloc_table(shell);
                table_set_static(state, global, namespace, Val::Table(shell));
                true
            }
            Val::Table(table) => state
                .gc
                .tables
                .get(table)
                .is_some_and(|t| t.deferred_fields_name().is_some()),
            _ => false,
        };
        if deferred {
            declarations(state)?
                .0
                .entry(namespace)
                .and_modify(|existing| existing.to_mut().extend_from_slice(methods))
                .or_insert(std::borrow::Cow::Borrowed(methods));
            return Ok(());
        }
    }
    let table = ensure_namespace(state, namespace)?;
    for &(name, native) in methods {
        table_set_rust_fn_static(state, table, name, native)?;
        crate::lua_api::stub_api::bind(state, lychee_lua_vm::Val::Table(table), namespace, name)?;
    }
    Ok(())
}

fn source_family(state: &LuaState) -> LuaResult<SourceFamily> {
    Ok(crate::lua_api::sim(state)?.profile.source_family)
}

pub(crate) fn install(lua: &mut Lua, profile: &RuntimeProfile) -> LuaResult<()> {
    crate::lua_api::stub_api::install(lua)?;
    let state = lua.state_mut();
    let pending = state
        .gc
        .alloc_userdata(lychee_lua_vm::vm::value::Userdata::new(Box::new(
            PendingNamespaces::default(),
        )));
    crate::lua_api::methods::registry_set(
        state,
        "api.pending",
        lychee_lua_vm::Val::Userdata(pending),
    );
    secure_transfer::install_inbox(state)?;
    if profile.source_family.is_mainline_family() {
        install_all!(state;
            behavioral_messaging::install, chromie_time::install, inventory_misc::loot,
            loot_journal::install, raid_locks::install, invasion_info::install,
            islands_queue::install, contribution_collector::install, character_creation::install,
            video_options::install, secure_transfer::install, prof_specs::install,
            allied_races::install, anima_diversion::install, ardenweald_gardening::install,
            arrow_callout_manager::install, character_misc::artifact_relic_forge_ui,
            azerite_empowered_item::install, azerite_essence::install, ui_misc::browser,
            character_misc::covenant_preview, encounter_events::install,
            encounter_warnings::install, event_toast_manager::install,
            generic_widget_display::install, heirloom_info::install, world_misc::house_exterior,
            housing_blueprint::install, world_misc::housing_customize_mode,
            housing_expert_mode::install, housing_inspect_mode::install,
            housing_neighborhood::install, world_misc::instance_leaver, item_interaction::install,
            legendary_crafting::install, character_misc::level_link, combat_misc::limited_input,
            lore_text::install, world_misc::neighborhood_initiative, perks_program::install,
            world_misc::quest_hub, remix_artifact_ui::install, scrapping_machine_ui::install,
            combat_misc::spectating_ui, combat_misc::spell_diminish, warband_scene::install,
        );
    }
    install_all!(state;
        soulbinds::install, social_misc::social_friends, tutorial::install, auction_house::install,
        inventory_misc::new_items, creature_info::install, heirloom::install,
        item_upgrade::install,
    );
    if profile.source_family == crate::SourceFamily::Mainline {
        shared_character_services::install(state)?;
    }
    install_all!(state;
        account_store::install, social_misc::guild, trade_info::install, report_system::install,
    );
    if profile.source_family != SourceFamily::WrathTitan {
        install_all!(state;
            achievement_telemetry::install, configuration_warnings::install,
            social_misc::social_contract_glue, mac_options::install,
        );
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
        install_all!(state;
            blizz_con2026::install, combat_misc::combat_log_internal, district_utils::install,
            flyout::install, inventory_misc::loot_frame, social_misc::name_util,
            world_misc::realm_list, reincarnation::install, character_misc::timerunning_ui,
            trainer::install,
        );
    }
    if profile.source_family != SourceFamily::Mainline {
        ui_misc::debug(state)?;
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
        inventory_misc::wow_token_ui(state)?;
    }
    install_all!(state;
        curve::register, timer::install, date_time::register,
        string_encoding::register_c_string_util,
    );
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
    if profile.source_family.is_mainline_family() {
        duration::install(state)?;
    }
    if profile.source_family == crate::SourceFamily::Mainline {
        install_all!(state;
            aura_container_util::install, ui_misc::log, death_recap::install,
            click_bindings::install, cooldown_viewer::install, nameplate_manager::install,
            ui_misc::key_bindings, combat_misc::combat_text, character_misc::toy_box_info,
            player_interaction_manager::install, ui_misc::cursor, ui_file_asset::install,
        );
    }
    install_all!(state;
        ui_misc::system, battle_net::install, friend_list::install, club::install,
        perks_activities::install, weekly_rewards::install, scenario::install, delves::install,
        damage_meter::install, group_finder::install, combat_log::install,
        instance_timers::install,
    );
    if crate::lua_api::sim(state)?
        .profile
        .source_family
        .is_mainline_family()
    {
        artifact::install(state)?;
    }
    install_all!(state;
        weapon_enchants::install, wow_token::install, world_loot::install, taxi::install,
        social_restrictions::install, social_services::install, secrets::install,
        major_factions::install, recent_allies::install, social_queue::install,
        reputation::install, ping::install, equipment_set::install, transmog_collection::install,
        transmog_sets::install, calendar::install, ui_misc::client_scene, lobby::install,
        legacy::install, adventure::install, covenant::install, pet_journal::install,
        stable::install, encounter_journal::install, class_talents::install,
        specialization::install, engraving::install, chat_type::install, macros::install,
        container::install, combat_audio::install, unit_power_bars::install, paper_doll::install,
        bank::install, discord::install, voice::install, guild_bank::install, housing::install,
        roleset::install, tts::install, skill_info::install, club_finder::install,
        product_choice::install, abbreviated_number_formatter::register,
        seconds_formatter::install, character_services::install, ui_widget_manager::install,
        zone_ability::install, activities::install, addons::install, color::install, cvar::install,
        game_rules::install, item::install, map::install, quest::install, social::install,
        spell::install, tooltip_info::install, ui::install, unit_auras::install,
    );
    Ok(())
}
