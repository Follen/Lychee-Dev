// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (GPL-3.0-only).
use super::*;
use crate::SimState;
#[derive(Debug, Default, Clone, Copy)]
pub struct PreferredPlay {
    pub loaded: bool,
    pub locale: u32,
    pub datacenter: u32,
    pub locale_changed: u32,
    pub datacenter_changed: u32,
    pub cooldown_days: u32,
    // Enum values are not published in the pinned docs; only the host supplies this.
    pub status: Option<u32>,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if !borrow_state(s)?.profile.source_family.is_mainline_family() {
        return Ok(());
    }
    crate::c_api::register_namespace(
        s,
        "C_GuildInfo",
        &[
            ("GetPreferredPlaySettings", read),
            ("RequestPreferredPlaySettings", request),
            ("SetPreferredPlaySettings", update),
            ("GetPreferredPlaySettingsFeatures", |s| {
                let host = borrow_state(s)?;
                let values = (
                    host.gameplay.guild.locale_changes,
                    host.gameplay.guild.datacenter_changes,
                );
                drop(host);
                values.into_stack(s)
            }),
        ],
    )
}
fn read(state: &mut LuaState) -> LuaResult<u32> {
    let input = borrow_state(state)?.gameplay.guild.preferences;
    state.push(Val::Bool(input.loaded));
    for value in [
        input.locale,
        input.datacenter,
        input.locale_changed,
        input.datacenter_changed,
        input.cooldown_days,
    ] {
        state.push(Val::Num(value.into()));
    }
    Ok(6)
}

// INFERRED: a server snapshot can complete the request synchronously offline.
fn request(state: &mut LuaState) -> LuaResult<u32> {
    let mut sim = borrow_state_mut(state)?;
    let started =
        sim.gameplay.guild.name.is_some() && sim.gameplay.guild.preferences.status.is_some();
    if started {
        sim.gameplay.guild.preferences.loaded = true;
    }
    let input = sim.gameplay.guild.preferences;
    drop(sim);
    if started {
        publish(state, input)?;
    }
    state.push(Val::Bool(started));
    Ok(1)
}

fn can_change(sim: &SimState) -> bool {
    sim.gameplay.guild.name.is_some()
        && sim
            .gameplay
            .guild
            .members
            .first()
            .is_some_and(|member| member.rank_index == 1)
        && sim.gameplay.guild.preferences.loaded
}

fn cooldown_expired(now: u32, changed: u32, days: u32) -> bool {
    changed == 0 || u64::from(now) >= u64::from(changed) + u64::from(days) * 86400
}

fn apply(sim: &mut SimState, locale: u32, datacenter: u32, now: u32) -> bool {
    if !can_change(sim) {
        return false;
    }
    let input = &mut sim.gameplay.guild.preferences;
    let change_locale = locale != 0 && locale != input.locale;
    let change_datacenter = datacenter != 0 && datacenter != input.datacenter;
    if change_locale
        && (!sim.gameplay.guild.locale_changes
            || !cooldown_expired(now, input.locale_changed, input.cooldown_days))
    {
        return false;
    }
    if change_datacenter
        && (!sim.gameplay.guild.datacenter_changes
            || !cooldown_expired(now, input.datacenter_changed, input.cooldown_days))
    {
        return false;
    }
    if change_locale {
        input.locale = locale;
        input.locale_changed = now;
    }
    if change_datacenter {
        input.datacenter = datacenter;
        input.datacenter_changed = now;
    }
    change_locale || change_datacenter
}

fn update(state: &mut LuaState) -> LuaResult<u32> {
    let locale = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    let datacenter = Option::<u32>::from_stack(state, 2)?.unwrap_or(0);
    let now = u32::try_from(crate::c_api::date_time::now(state)?).unwrap_or_default();
    let mut sim = borrow_state_mut(state)?;
    let started = apply(&mut sim, locale, datacenter, now);
    let input = sim.gameplay.guild.preferences;
    drop(sim);
    if started {
        publish(state, input)?;
    }
    state.push(Val::Bool(started));
    Ok(1)
}

fn publish(state: &mut LuaState, input: PreferredPlay) -> LuaResult<()> {
    if let Some(status) = input.status {
        crate::lua_api::frame::event(
            state,
            "GUILD_PREFERRED_PLAY_SETTINGS_UPDATED",
            &[
                Val::Num(status.into()),
                Val::Num(input.locale.into()),
                Val::Num(input.datacenter.into()),
                Val::Num(input.locale_changed.into()),
                Val::Num(input.datacenter_changed.into()),
            ],
        )?;
    }
    Ok(())
}
