use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{methods::call_function_state, sim},
};
use lychee_lua_vm::{LuaApiMut, LuaResult, Val, vm::state::LuaState};
use std::ops::RangeInclusive;
#[derive(Clone)]
pub struct Region {
    pub x: RangeInclusive<f64>,
    pub y: RangeInclusive<f64>,
    pub file_id: u32,
    pub atlas: Option<String>,
    pub placement: [f64; 6],
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        s,
        "C_Map",
        &[("GetMapHighlightInfoAtPosition", |s| {
            let map = u32::from_stack(s, 1)?;
            let x = f64::from_stack(s, 2)?;
            let y = f64::from_stack(s, 3)?;
            let h = sim(s)?;
            let distance = |r: &Region| {
                let dx = (r.x.start() + r.x.end()) * 0.5 - x;
                let dy = (r.y.start() + r.y.end()) * 0.5 - y;
                dx * dx + dy * dy
            };
            let hit = h
                .gameplay
                .map_highlights
                .get(&map)
                .and_then(|regions| {
                    regions
                        .iter()
                        .filter(|r| r.x.contains(&x) && r.y.contains(&y))
                        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
                })
                .cloned();
            drop(h);
            let Some(r) = hit else { return Ok(0) };
            (r.file_id, r.atlas).into_stack(s)?;
            for n in r.placement {
                n.into_stack(s)?;
            }
            Ok(8)
        })],
    )?;
    crate::c_api::register_namespace(
        s,
        "C_DeathInfo",
        &[
            ("GetCorpseMapPosition", position::<false>),
            ("GetDeathReleasePosition", position::<true>),
        ],
    )
}
fn position<const RELEASE: bool>(s: &mut LuaState) -> LuaResult<u32> {
    let map = u32::from_stack(s, 1)?;
    let h = sim(s)?;
    let pos = if RELEASE {
        &h.gameplay.spirit_healers
    } else {
        &h.gameplay.corpses
    }
    .get(&map)
    .copied();
    drop(h);
    let Some((x, y)) = pos else { return Ok(0) };
    let factory = s.get_global_val("CreateVector2D");
    call_function_state(s, factory, &[Val::Num(x), Val::Num(y)])?.into_stack(s)
}
