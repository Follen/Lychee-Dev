// Adapted from Osso/wow-ui-sim@41075c91 (c_api/reincarnation.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::methods::create_string;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Default)]
pub struct ReincarnationState {
    pub active: bool,
    pub character: Option<ReincarnatingCharacter>,
}

pub struct ReincarnatingCharacter {
    pub guid: String,
    pub name: String,
    pub class_name: String,
    pub level: u32,
}

fn start_reincarnation(state: &mut LuaState) -> LuaResult<u32> {
    let character = read_character(state)?;
    sim_mut(state)?.gameplay.reincarnation.start(character);
    Ok(0)
}

fn read_character(state: &LuaState) -> LuaResult<ReincarnatingCharacter> {
    Ok(ReincarnatingCharacter {
        guid: String::from_stack(state, 1)?,
        name: String::from_stack(state, 2)?,
        class_name: String::from_stack(state, 3)?,
        level: u32::from_stack(state, 4)?,
    })
}

fn get_character(state: &mut LuaState) -> LuaResult<u32> {
    let character = sim(state)?
        .gameplay
        .reincarnation
        .character
        .as_ref()
        .map(|c| {
            (
                c.guid.clone(),
                c.name.clone(),
                c.class_name.clone(),
                c.level,
            )
        });
    let Some((guid, name, class_name, level)) = character else {
        for _ in 0..4 {
            state.push(Val::Nil);
        }
        return Ok(4);
    };
    let guid = create_string(state, &guid);
    state.push(guid);
    let name = create_string(state, &name);
    state.push(name);
    let class_name = create_string(state, &class_name);
    state.push(class_name);
    state.push(Val::Num(f64::from(level)));
    Ok(4)
}

fn is_reincarnating(state: &mut LuaState) -> LuaResult<u32> {
    let active = sim(state)?.gameplay.reincarnation.active;
    state.push(Val::Bool(active));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_Reincarnation",
        &[
            ("StartReincarnation", start_reincarnation),
            ("GetReincarnatingCharacter", get_character),
            ("IsReincarnating", is_reincarnating),
        ],
    )
}

impl ReincarnationState {
    fn start(&mut self, character: ReincarnatingCharacter) {
        self.active = true;
        self.character = Some(character);
    }
}
