// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_discord.rs, GPL-3.0-only).
use crate::{bridge::FromStack, lua_api::methods::*};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use std::collections::HashMap;
#[derive(Debug, Clone, Default)]
pub struct DiscordChannel {
    pub name: String,
    pub linkable: bool,
}
#[derive(Debug, Clone, Default)]
pub struct DiscordServer {
    pub name: String,
    pub channels: Vec<DiscordChannel>,
}
#[derive(Debug, Clone, Default)]
pub struct DiscordState {
    pub voice_enabled: bool,
    pub oauth_authorized: bool,
    pub auth_refresh_requested: bool,
    /// Linked `(server name, channel name)` recorded by `C_Discord.GuildLink`.
    pub guild_link: Option<(String, String)>,
    pub guild_settings: HashMap<i32, bool>,
    pub server_update_requested: bool,
    pub guild_lobby_update_requested: bool,
    pub user_id: Option<String>,
    /// Known Discord user display names keyed by decimal user ID.
    pub user_names: HashMap<String, String>,
    pub display_name_type: i32,
    pub servers: Vec<DiscordServer>,
}
fn authorize(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?.gameplay.discord.oauth_authorized = true;
    Ok(0)
}

fn get_discord_channel_name(state: &mut LuaState) -> LuaResult<u32> {
    let server_index = i32::from_stack(state, 1)?;
    let channel_index = i32::from_stack(state, 2)?;
    let name = borrow_state(state)?
        .gameplay
        .discord
        .channel_name(server_index, channel_index)
        .unwrap_or_default()
        .to_string();
    push_optional_string(state, Some(&name));
    Ok(1)
}

fn get_discord_user_id(state: &mut LuaState) -> LuaResult<u32> {
    let user_id = borrow_state(state)?.gameplay.discord.user_id.clone();
    push_optional_string(state, Some(user_id.as_deref().unwrap_or_default()));
    Ok(1)
}

fn get_discord_user_name(state: &mut LuaState) -> LuaResult<u32> {
    // ItemRefHandlers passes `tonumber(discordUserID)`; key both forms by decimal text.
    let user_id = match crate::bridge::stack_val(state, 1) {
        Val::Num(id) => format!("{id:.0}"),
        _ => Option::<String>::from_stack(state, 1)?.unwrap_or_default(),
    };
    // INFERRED: unknown users yield an empty name; the return is non-nilable.
    let name = borrow_state(state)?
        .gameplay
        .discord
        .user_names
        .get(&user_id)
        .cloned()
        .unwrap_or_default();
    push_optional_string(state, Some(&name));
    Ok(1)
}

fn get_display_name_type(state: &mut LuaState) -> LuaResult<u32> {
    let display_name_type = borrow_state(state)?.gameplay.discord.display_name_type;
    state.push(Val::Num(f64::from(display_name_type)));
    Ok(1)
}

fn get_guild_link_status(state: &mut LuaState) -> LuaResult<u32> {
    let link = borrow_state(state)?.gameplay.discord.guild_link.clone();
    let (server, channel) = link.clone().unwrap_or_default();
    state.push(Val::Bool(link.is_some()));
    push_optional_string(state, Some(&channel));
    push_optional_string(state, Some(&server));
    Ok(3)
}

fn get_num_discord_channels(state: &mut LuaState) -> LuaResult<u32> {
    let server_index = i32::from_stack(state, 1)?;
    let count = borrow_state(state)?
        .gameplay
        .discord
        .server(server_index)
        .map(|server| server.channels.len());
    state.push(Val::Num(count.unwrap_or(0) as f64));
    state.push(Val::Bool(count.is_some()));
    Ok(2)
}

fn get_num_discord_servers(state: &mut LuaState) -> LuaResult<u32> {
    let count = borrow_state(state)?.gameplay.discord.servers.len();
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn get_server_linkable_channels(state: &mut LuaState) -> LuaResult<u32> {
    let server_index = i32::from_stack(state, 1)?;
    let channels = borrow_state(state)?
        .gameplay
        .discord
        .linkable_channel_names(server_index);
    let table = string_array_table(state, &channels);
    state.push(table);
    Ok(1)
}

fn get_server_name(state: &mut LuaState) -> LuaResult<u32> {
    let server_index = i32::from_stack(state, 1)?;
    let name = borrow_state(state)?
        .gameplay
        .discord
        .server_name(server_index)
        .map(str::to_string);
    push_optional_string(state, name.as_deref());
    Ok(1)
}

fn guild_link(state: &mut LuaState) -> LuaResult<u32> {
    let server_index = i32::from_stack(state, 1)?;
    let channel_index = i32::from_stack(state, 2)?;
    let mut sim = borrow_state_mut(state)?;
    let discord = &mut sim.gameplay.discord;
    let server = discord.server_name(server_index).map(str::to_string);
    let channel = discord
        .channel_name(server_index, channel_index)
        .map(str::to_string);
    if let Some(link) = server.zip(channel) {
        discord.guild_link = Some(link);
    }
    Ok(0)
}

fn guild_unlink(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?.gameplay.discord.guild_link = None;
    Ok(0)
}

fn is_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let host = borrow_state(state)?;
    let enabled = host
        .cvars
        .get(
            &host.world,
            host.data_provider.as_ref(),
            "discordClientEnabled",
        )
        .is_some_and(|v| crate::cvars::CVarStorage::bool_value(&v));
    drop(host);
    state.push(Val::Bool(enabled));
    Ok(1)
}

fn is_guild_channel_linked(state: &mut LuaState) -> LuaResult<u32> {
    let linked = borrow_state(state)?.gameplay.discord.guild_link.is_some();
    state.push(Val::Bool(linked));
    Ok(1)
}

fn is_guild_setting_set(state: &mut LuaState) -> LuaResult<u32> {
    let setting = i32::from_stack(state, 1)?;
    let is_set = borrow_state(state)?
        .gameplay
        .discord
        .guild_settings
        .get(&setting)
        .copied()
        .unwrap_or(false);
    state.push(Val::Bool(is_set));
    Ok(1)
}

fn is_user_oauthed(state: &mut LuaState) -> LuaResult<u32> {
    let authorized = borrow_state(state)?.gameplay.discord.oauth_authorized;
    state.push(Val::Bool(authorized));
    Ok(1)
}

fn refresh_auth(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?
        .gameplay
        .discord
        .auth_refresh_requested = true;
    Ok(0)
}

fn set_guild_setting(state: &mut LuaState) -> LuaResult<u32> {
    let setting = i32::from_stack(state, 1)?;
    let enabled = bool::from_stack(state, 2)?;
    borrow_state_mut(state)?
        .gameplay
        .discord
        .guild_settings
        .insert(setting, enabled);
    Ok(0)
}

fn update_discord_servers(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?
        .gameplay
        .discord
        .server_update_requested = true;
    Ok(0)
}

fn update_guild_lobby(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?
        .gameplay
        .discord
        .guild_lobby_update_requested = true;
    Ok(0)
}

fn push_optional_string(state: &mut LuaState, value: Option<&str>) {
    match value {
        Some(value) => {
            let value = create_string(state, value);
            state.push(value);
        }
        None => state.push(Val::Nil),
    }
}

fn string_array_table(state: &mut LuaState, values: &[String]) -> Val {
    let table = create_table(state);
    let Val::Table(table_ref) = table else {
        return Val::Nil;
    };
    for (index, value) in values.iter().enumerate() {
        let value = create_string(state, value);
        table_set_num(state, table_ref, (index + 1) as f64, value);
    }
    Val::Table(table_ref)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    if !borrow_state(state)?
        .profile
        .source_family
        .is_mainline_family()
    {
        return Ok(());
    }
    super::register_namespace(
        state,
        "C_Discord",
        &[
            ("Authorize", authorize),
            ("GetDiscordChannelName", get_discord_channel_name),
            ("GetDiscordUserID", get_discord_user_id),
            ("GetDiscordUserName", get_discord_user_name),
            ("GetDisplayNameType", get_display_name_type),
            ("GetGuildLinkStatus", get_guild_link_status),
            ("GetNumDiscordChannels", get_num_discord_channels),
            ("GetNumDiscordServers", get_num_discord_servers),
            ("GetServerLinkableChannels", get_server_linkable_channels),
            ("GetServerName", get_server_name),
            ("GuildLink", guild_link),
            ("GuildUnlink", guild_unlink),
            ("IsEnabled", is_enabled),
            ("IsGuildChannelLinked", is_guild_channel_linked),
            ("IsGuildSettingSet", is_guild_setting_set),
            ("IsUserOAuthed", is_user_oauthed),
            ("RefreshAuth", refresh_auth),
            ("SetGuildSetting", set_guild_setting),
            ("UpdateDiscordServers", update_discord_servers),
            ("UpdateGuildLobby", update_guild_lobby),
        ],
    )
}

impl DiscordState {
    pub fn server(&self, server_index: i32) -> Option<&DiscordServer> {
        self.servers.get(one_based_index(server_index)?)
    }

    pub fn channel_name(&self, server_index: i32, channel_index: i32) -> Option<&str> {
        self.server(server_index)?
            .channels
            .get(one_based_index(channel_index)?)
            .map(|channel| channel.name.as_str())
    }

    pub fn server_name(&self, server_index: i32) -> Option<&str> {
        self.server(server_index).map(|server| server.name.as_str())
    }

    pub fn linkable_channel_names(&self, server_index: i32) -> Vec<String> {
        self.server(server_index)
            .map(|server| {
                server
                    .channels
                    .iter()
                    .filter(|channel| channel.linkable)
                    .map(|channel| channel.name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }
}
fn one_based_index(index: i32) -> Option<usize> {
    usize::try_from(index.checked_sub(1)?).ok()
}
