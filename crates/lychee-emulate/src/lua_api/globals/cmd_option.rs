// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/security/cmd_option.rs, GPL-3.0-only).
use super::*;
use crate::SimState;

pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("SecureCmdOptionParse", |s| {
        let Some(text) = Option::<String>::from_stack(s, 1)? else {
            return Val::Nil.into_stack(s);
        };
        let h = sim(s)?;
        let selection = text.split(';').find_map(|clause| resolve(clause, &h));
        drop(h);
        match selection {
            Some((value, unit)) => (value, unit.map(str::to_owned)).into_stack(s),
            None => Ok(0),
        }
    })
}
fn selector(condition: &str) -> Option<&str> {
    let c = condition.trim();
    c.strip_prefix('@')
        .or_else(|| c.strip_prefix("target="))
        .or_else(|| c.strip_prefix("unit="))
        .map(str::trim)
        .filter(|v| !v.is_empty())
}
fn resolve<'a>(clause: &'a str, h: &SimState) -> Option<(&'a str, Option<&'a str>)> {
    let mut tail = clause.trim();
    if !tail.starts_with('[') {
        return Some((tail, None));
    }
    let mut selected = None;
    while let Some(group) = tail.strip_prefix('[') {
        let (conditions, rest) = group.split_once(']')?;
        tail = rest.trim_start();
        let unit = conditions.rsplit(',').find_map(selector);
        if selected.is_none()
            && conditions
                .split(',')
                .all(|c| matches_condition(h, unit.unwrap_or("target"), c.trim()))
        {
            selected = Some(unit);
        }
    }
    selected.map(|unit| (tail, unit))
}
fn matches_condition(h: &SimState, token: &str, cond: &str) -> bool {
    if cond.is_empty() || selector(cond).is_some() {
        return true;
    }
    let lower = cond.to_ascii_lowercase();
    let (name, arg) = lower.split_once(':').unwrap_or((&lower, ""));
    let inverted = name.starts_with("no");
    let name = name.strip_prefix("no").unwrap_or(name);
    let g = &h.gameplay;
    let pages = &g.action_bar.pages;
    let one_of = |n: u32| {
        if arg.is_empty() {
            n != 0
        } else {
            arg.split('/').any(|v| v.parse::<u32>() == Ok(n))
        }
    };
    let actual = match name {
        "combat" => h.world.in_combat,
        "exists" => super::unit_identity::unit(h, token).is_some(),
        "dead" => super::unit_identity::unit(h, token).is_some_and(|u| u.health <= 0),
        "harm" => super::group::reaction_for(h, "player", token).is_some_and(|r| r < 4),
        "help" => super::group::reaction_for(h, "player", token).is_some_and(|r| r > 4),
        "pet" => h.world.units.contains_key("pet"),
        "petbattle" => h.pet_battle,
        "vehicleui" => g.vehicle.has_vehicle_ui,
        "unithasvehicleui" => {
            if token == "player" {
                g.vehicle.has_vehicle_ui
            } else {
                g.unit_status.get(token).is_some_and(|u| u.target_vehicle)
            }
        }
        "overridebar" => pages.has_override_action_bar,
        "possessbar" => pages.possess_bar_visible,
        "bonusbar" => {
            pages.has_bonus_action_bar && one_of((pages.bonus_bar_index - 6).max(0) as u32)
        }
        "extrabar" => pages.extra_spell.is_some(),
        "bar" | "actionbar" => one_of(g.action_bar.page),
        "form" | "stance" => one_of(
            g.shapes
                .forms
                .iter()
                .position(|f| f.is_active)
                .map_or(0, |i| i as u32 + 1),
        ),
        "spec" => one_of(g.specialization_index.unwrap_or_default()),
        "group" => match arg {
            "raid" => g.group.raid,
            "party" => !g.group.raid && !g.group.roles.is_empty(),
            "" => g.group.raid || !g.group.roles.is_empty(),
            _ => false,
        },
        "mod" | "modifier" => {
            let k = &g.keyboard;
            if arg.is_empty() {
                k.shift || k.control || k.alt
            } else {
                arg.split('/').any(|key| match key {
                    "shift" => k.shift,
                    "ctrl" | "control" => k.control,
                    "alt" => k.alt,
                    _ => false,
                })
            }
        }
        _ => return false,
    };
    actual != inverted
}
