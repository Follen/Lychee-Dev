use crate::{bridge::IntoStack, lua_api::sim};
use lychee_lua_vm::{LuaApiMut, LuaResult, vm::state::LuaState};
#[derive(Default, Clone)]
pub struct Azerite {
    pub slot: u32,
    pub power: u32,
    pub unlimited_power: u32,
    pub xp: u32,
    pub max_xp: u32,
    pub maxed: bool,
    pub disabled: bool,
    pub unlimited: bool,
}
#[derive(Default, Clone)]
pub struct Artifact {
    pub item: u32,
    pub alt_item: u32,
    pub name: String,
    pub icon: String,
    pub xp: f64,
    pub spent: u32,
    pub quality: u32,
    pub appearance: u32,
    pub modifier: u32,
    pub item_appearance: u32,
    pub alt_appearance: u32,
    pub alt_on_top: bool,
    pub tier: u32,
    pub maxed: bool,
    pub disabled: bool,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    c_ns!(s, "C_AzeriteItem", {
        "FindActiveAzeriteItem" => |s| {
            use crate::lua_api::methods::*;
            let a = some_or_return!(sim(s)?.gameplay.azerite.clone(), Ok(0));
            let api = s.get_global_val("ItemLocation");
            let make = table_get(s, api, "CreateFromEquipmentSlot");
            if make.is_nil() {
                return create_table_with_fields(
                    s,
                    &[("equipmentSlotIndex", lychee_lua_vm::Val::Num(a.slot.into()))],
                )
                .into_stack(s);
            }
            call_function_state(s, make, &[api, lychee_lua_vm::Val::Num(a.slot.into())])?
                .into_stack(s)
        },
        "HasActiveAzeriteItem" => sim_get!(|h| h.gameplay.azerite.is_some()),
        "IsAzeriteItemAtMaxLevel" => sim_get!(|h| h.gameplay.azerite.as_ref().is_some_and(|a| a.maxed)),
        "IsAzeriteItemEnabled" => sim_get!(|h| h.gameplay.azerite.as_ref().is_some_and(|a| !a.disabled)),
        "IsUnlimitedLevelingUnlocked" => sim_get!(|h| {
            h.gameplay.azerite.as_ref().is_some_and(|a| a.unlimited)
        }),
        "GetPowerLevel" => sim_get!(|h| h.gameplay.azerite.as_ref().map(|a| a.power)),
        "GetUnlimitedPowerLevel" => sim_get!(|h| h.gameplay.azerite.as_ref().map(|a| a.unlimited_power)),
        "GetAzeriteItemXPInfo" => |s| {
            let v = sim(s)?.gameplay.azerite.as_ref().map(|a| (a.xp, a.max_xp));
            match v {
                Some(t) => t.into_stack(s),
                None => Ok(0),
            }
        },
    })?;
    s.register_function(
        "HasArtifactEquipped",
        sim_get!(|h| h.gameplay.equipped_artifact.is_some()),
    )?;
    c_ns!(s, "C_ArtifactUI", {
        "GetEquippedArtifactInfo" => |s| {
            let a = some_or_return!(sim(s)?.gameplay.equipped_artifact.clone(), Ok(0));
            (a.item, a.alt_item, a.name, a.icon).into_stack(s)?;
            (a.xp, a.spent, a.quality, a.appearance).into_stack(s)?;
            (
                a.modifier,
                a.item_appearance,
                a.alt_appearance,
                a.alt_on_top,
            )
                .into_stack(s)?;
            a.tier.into_stack(s)?;
            Ok(13)
        },
        "IsEquippedArtifactMaxed" => sim_get!(|h| {
            h.gameplay
                .equipped_artifact
                .as_ref()
                .is_some_and(|a| a.maxed)
        }),
        "IsEquippedArtifactDisabled" => sim_get!(|h| {
            h.gameplay
                .equipped_artifact
                .as_ref()
                .is_some_and(|a| a.disabled)
        }),
        "IsAtForge" => sim_get!(|h| h.gameplay.at_artifact_forge),
    })
}
