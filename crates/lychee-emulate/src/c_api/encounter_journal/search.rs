// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/missing_surface/encounter_journal/search.rs, GPL-3.0-only).
use super::*;
#[derive(Debug, Default, Clone)]
pub struct SearchResult {
    pub id: u32,
    pub kind: u8,
    pub difficulty_id: u32,
    pub instance_id: u32,
    pub encounter_id: u32,
    pub icon: u32,
    pub item_link: String,
}
const MAX_SEARCH_RESULTS: usize = 200;
const MAX_SEARCH_SECTIONS: usize = 5000;

pub(super) fn ej_set_search(state: &mut LuaState) -> LuaResult<u32> {
    let text = String::from_stack(state, 1).unwrap_or_default();
    let results = compute_search_results(&text, &*catalog(state)?);
    let mut sim = borrow_state_mut(state)?;
    sim.gameplay.encounters.search_text = text;
    sim.gameplay.encounters.search_finished = true;
    sim.gameplay.encounters.search_results = results;
    Ok(0)
}

pub(super) fn ej_clear_search(state: &mut LuaState) -> LuaResult<u32> {
    let mut sim = borrow_state_mut(state)?;
    sim.gameplay.encounters.search_text.clear();
    sim.gameplay.encounters.search_results.clear();
    sim.gameplay.encounters.search_finished = true;
    Ok(0)
}

pub(super) fn ej_end_search(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?.gameplay.encounters.search_finished = true;
    Ok(0)
}

pub(super) fn ej_get_search_size(state: &mut LuaState) -> LuaResult<u32> {
    let n = borrow_state(state)?
        .gameplay
        .encounters
        .search_results
        .len();
    state.push(Val::Num(n as f64));
    Ok(1)
}

pub(super) fn ej_get_search_progress(state: &mut LuaState) -> LuaResult<u32> {
    let n = borrow_state(state)?
        .gameplay
        .encounters
        .search_results
        .len();
    state.push(Val::Num(n as f64));
    Ok(1)
}

pub(super) fn ej_get_num_search_results(state: &mut LuaState) -> LuaResult<u32> {
    let n = borrow_state(state)?
        .gameplay
        .encounters
        .search_results
        .len();
    state.push(Val::Num(n as f64));
    Ok(1)
}

pub(super) fn ej_get_search_result(state: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1).unwrap_or(0) as usize;
    let result = {
        let sim = borrow_state(state)?;
        if index == 0 || index > sim.gameplay.encounters.search_results.len() {
            return Ok(0);
        }
        sim.gameplay.encounters.search_results[index - 1].clone()
    };
    let link = create_string(state, &result.item_link);
    state.push(Val::Num(result.id as f64));
    state.push(Val::Num(result.kind as f64));
    state.push(Val::Num(result.difficulty_id as f64));
    state.push(Val::Num(result.instance_id as f64));
    state.push(Val::Num(result.encounter_id as f64));
    state.push(link);
    state.push(Val::Num(result.icon as f64));
    Ok(7)
}

pub(super) fn ej_is_search_finished(state: &mut LuaState) -> LuaResult<u32> {
    let finished = borrow_state(state)?.gameplay.encounters.search_finished;
    state.push(Val::Bool(finished));
    Ok(1)
}

fn compute_search_results(query: &str, catalog: &catalog::Catalog) -> Vec<SearchResult> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut results = Vec::new();
    append_instance_results(catalog, &needle, &mut results);
    append_encounter_results(catalog, &needle, &mut results);
    append_section_results(catalog, &needle, &mut results);
    results
}

fn append_instance_results(
    catalog: &catalog::Catalog,
    needle: &str,
    results: &mut Vec<SearchResult>,
) {
    for instance in catalog.instances.iter() {
        if results.len() >= MAX_SEARCH_RESULTS {
            return;
        }

        if matches_search_text(&instance.name, needle) {
            results.push(SearchResult {
                id: instance.id,
                kind: 1,
                instance_id: instance.id,
                ..Default::default()
            });
        }
    }
}

fn append_encounter_results(
    catalog: &catalog::Catalog,
    needle: &str,
    results: &mut Vec<SearchResult>,
) {
    for encounter in catalog.encounters.iter() {
        if results.len() >= MAX_SEARCH_RESULTS {
            return;
        }

        if matches_search_text(&encounter.name, needle) {
            results.push(SearchResult {
                id: encounter.id,
                kind: 2,
                instance_id: encounter.instance_id,
                encounter_id: encounter.id,
                ..Default::default()
            });
        }
    }
}

fn append_section_results(
    catalog: &catalog::Catalog,
    needle: &str,
    results: &mut Vec<SearchResult>,
) {
    for section in catalog.sections.iter().take(MAX_SEARCH_SECTIONS) {
        if results.len() >= MAX_SEARCH_RESULTS {
            return;
        }

        if matches_search_text(&section.title, needle) {
            results.push(SearchResult {
                id: section.id,
                kind: 3,
                instance_id: 0,
                encounter_id: section.encounter_id,
                ..Default::default()
            });
        }
    }
}

fn matches_search_text(text: &str, lowercase_needle: &str) -> bool {
    text.to_ascii_lowercase().contains(lowercase_needle)
}
