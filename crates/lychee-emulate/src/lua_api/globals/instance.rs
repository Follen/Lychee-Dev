use super::*;

#[derive(Debug, Default, Clone)]
pub struct Instance {
    pub name: String,
    pub kind: String,
    pub difficulty_name: String,
    pub max_players: u32,
    pub dynamic_difficulty: u32,
    pub dynamic: bool,
    pub id: u32,
    pub group_size: u32,
    pub lfg_dungeon: Option<u32>,
    pub world_tier: bool,
    pub rated_arena: bool,
    pub brawl: bool,
}

#[derive(Debug, Default, Clone)]
pub struct Difficulty {
    pub name: String,
    pub kind: String,
    pub flags: u32,
    pub toggle: Option<u32>,
    pub min_players: u32,
    pub max_players: u32,
}
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("GetDifficultyInfo", |s| {
        let id = u32::from_stack(s, 1)?;
        let row = sim(s)?.gameplay.difficulties.get(&id).cloned();
        let Some(row) = row else { return Ok(0) };
        let flag = |bit: u32| row.flags & bit != 0;
        (row.name, row.kind).into_stack(s)?;
        (flag(1), flag(8), flag(64), flag(128)).into_stack(s)?;
        (row.toggle, flag(16), row.min_players, row.max_players).into_stack(s)?;
        flag(4).into_stack(s)?;
        Ok(11)
    })?;
    lua.register_function("GetDungeonDifficultyID", |s| {
        let h = sim(s)?;
        let n = h
            .gameplay
            .selected_dungeon_difficulty
            .or(h.gameplay.instance_difficulty)
            .filter(|&id| id > 0)
            .unwrap_or(1);
        drop(h);
        n.into_stack(s)
    })?;
    lua.register_function("GetRaidDifficultyID", |s| {
        let n = sim(s)?.gameplay.selected_raid_difficulty.unwrap_or(14);
        n.into_stack(s)
    })?;
    lua.register_function("GetLegacyRaidDifficultyID", |s| {
        let n = sim(s)?
            .gameplay
            .selected_legacy_raid_difficulty
            .unwrap_or(3);
        n.into_stack(s)
    })?;
    lua.register_function("IsInJailersTower", |s| {
        let v = sim(s)?.gameplay.in_jailers_tower;
        v.into_stack(s)
    })?;
    lua.register_function("IsAccountSecured", |s| {
        let v = sim(s)?.gameplay.account.secured;
        v.into_stack(s)
    })?;
    lua.register_function("GetInstanceInfo", |s| {
        let host = sim(s)?;
        let instance = host.gameplay.instance.clone().unwrap_or_else(|| Instance {
            name: host.world.zone_name.clone(),
            kind: "none".into(),
            ..Instance::default()
        });
        let difficulty = host.gameplay.instance_difficulty.unwrap_or(0);
        let include_tier = host.profile.source_family == crate::SourceFamily::Mainline
            && host.profile.interface_version >= 120007;
        drop(host);
        (instance.name, instance.kind, difficulty).into_stack(s)?;
        (
            instance.difficulty_name,
            instance.max_players,
            instance.dynamic_difficulty,
        )
            .into_stack(s)?;
        (instance.dynamic, instance.id, instance.group_size).into_stack(s)?;
        instance.lfg_dungeon.into_stack(s)?;
        if include_tier {
            instance.world_tier.into_stack(s)?;
            return Ok(11);
        }
        Ok(10)
    })?;
    lua.register_function("IsInInstance", |s| {
        let kind = sim(s)?.gameplay.instance.as_ref().map(|i| i.kind.clone());
        (kind.is_some(), kind.unwrap_or_else(|| "none".into())).into_stack(s)
    })?;
    lua.register_function("IsInLFGDungeon", |s| {
        let lfg = sim(s)?
            .gameplay
            .instance
            .as_ref()
            .is_some_and(|i| i.lfg_dungeon.is_some());
        lfg.into_stack(s)
    })?;
    lua.register_function("IsActiveBattlefieldArena", |s| {
        let host = sim(s)?;
        let i = host.gameplay.instance.as_ref();
        let result = (
            i.is_some_and(|i| i.kind == "arena"),
            i.is_some_and(|i| i.rated_arena),
        );
        drop(host);
        result.into_stack(s)
    })
}
