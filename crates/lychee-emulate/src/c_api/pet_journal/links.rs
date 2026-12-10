// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_pet_journal.rs, GPL-3.0-only).
use super::*;
fn retail_battle_pet_link(state: &mut LuaState) -> LuaResult<u32> {
    let id = String::from_stack(state, 1)?;
    let Some(pet) = find_pet_by_pet_id(state, &id).filter(|pet| pet.is_collected) else {
        return Ok(0);
    };
    let link = encode_retail_battle_pet_link(state, &pet);
    let value = create_string(state, &link);
    state.push(value);
    Ok(1)
}

fn encode_retail_battle_pet_link(state: &mut LuaState, pet: &PetData) -> String {
    let Some(display) = pet.journal_display_id() else {
        return String::new();
    };
    let (health, power, speed, stats_quality) = pet_stats(pet);
    let raw = stats_quality - 1;
    if !(0..=8).contains(&raw) {
        return String::new();
    }
    let color = format!("{:08x}", crate::c_api::color::quality(state, raw));
    let PetData {
        species_id,
        level,
        pet_id,
        name,
        ..
    } = pet;
    format!(
        "|c{color}|Hbattlepet:{species_id}:{level}:{raw}:{health}:{power}:{speed}:{pet_id}:{display}|h[{name}]|h|r"
    )
}

fn forever_battle_pet_link(state: &mut LuaState) -> LuaResult<u32> {
    let id = String::from_stack(state, 1)?;
    let Some(pet) = find_pet_by_pet_id(state, &id).filter(|pet| pet.is_collected) else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let link = encode_forever_companion_link(&pet);
    let value = create_string(state, &link);
    state.push(value);
    Ok(1)
}

fn encode_forever_companion_link(pet: &PetData) -> String {
    let (health, power, speed, rarity) = pet_stats(pet);
    let name = pet.custom_name.as_deref().unwrap_or(&pet.name);
    format!(
        "|Hbattlepet:{}:{}:{rarity}:{health}:{power}:{speed}|h[{name}]|h",
        pet.species_id, pet.level
    )
}

fn companion_link_at_index(state: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1)?;
    let row = {
        let sim = borrow_state(state)?;
        index
            .checked_sub(1)
            .and_then(|slot| displayed_pets(&sim).nth(slot as usize))
            .map(|pet| (pet.species_id, pet.name.clone()))
    };
    let link = row.map_or_else(String::new, |(species, name)| {
        let color = match borrow_state(state)
            .ok()
            .map(|host| host.data_provider.global_color("NORMAL_FONT_COLOR"))
        {
            Some(crate::DataLookup::Found { value, .. }) => value,
            _ => 0xffff00ff,
        };
        let [a, r, g, b] = color.to_be_bytes();
        format!("|c{a:02x}{r:02x}{g:02x}{b:02x}|Hnonbattlepet:{species}|h[{name}]|h|r")
    });
    let value = create_string(state, &link);
    state.push(value);
    Ok(1)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if !borrow_state(s)?.profile.source_family.is_mainline_family() {
        return Ok(());
    }
    let forever = borrow_state(s)?.profile.source_family == crate::SourceFamily::Forever;
    if forever {
        crate::c_api::register_namespace(
            s,
            "C_PetJournal",
            &[
                ("GetBattlePetLink", forever_battle_pet_link),
                ("GetNonBattlePetLinkByIndex", companion_link_at_index),
            ],
        )
    } else {
        crate::c_api::register_namespace(
            s,
            "C_PetJournal",
            &[("GetBattlePetLink", retail_battle_pet_link)],
        )
    }
}
