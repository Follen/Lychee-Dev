// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (loader/addon.rs, GPL-3.0-only).
use super::*;

/// FrameXML libraries have independent Lua definitions in each environment.
/// XML frames belong to the ordinary pass and are constructed exactly once.
pub(super) fn prepare_dependencies(state: &mut LuaState, addon: &Addon) -> LuaResult<()> {
    if addon.origin != SourceOrigin::Blizzard || !addon.manifest.secure {
        return Ok(());
    }
    let mut visited = BTreeSet::new();
    for dep in addon
        .manifest
        .required
        .iter()
        .chain(&addon.manifest.optional)
    {
        replay(state, dep, &mut visited)?;
    }
    Ok(())
}

fn replay(state: &mut LuaState, name: &str, visited: &mut BTreeSet<String>) -> LuaResult<()> {
    let key = name.to_ascii_lowercase();
    if !visited.insert(key.clone()) {
        return Ok(());
    }
    let ordinary = {
        let s = sim(state)?;
        if s.addons.secure_libraries.contains(&key) {
            return Ok(());
        }
        let Some(a) = s.addons.get(name) else {
            return Ok(());
        };
        if a.origin != SourceOrigin::Blizzard || a.manifest.secure || a.status != Status::Loaded {
            return Ok(());
        }
        a.clone()
    };
    for dep in ordinary
        .manifest
        .required
        .iter()
        .chain(&ordinary.manifest.optional)
    {
        replay(state, dep, visited)?;
    }
    let mut secure = ordinary;
    secure.manifest.secure = true;
    let roots = registry_table_or_create(state, "addon.secure_private");
    let private = create_table(state);
    table_set(state, roots, &secure.name, private);
    let mut active = BTreeSet::new();
    for file in &secure.manifest.files {
        let path = &file.path;
        if file.secure.is_none() && !file.global_only && path.to_ascii_lowercase().ends_with(".lua")
        {
            execute_manifest_file(state, &secure, file, private, &mut active).map_err(|e| {
                runtime_error(format!("{} secure library / {path}: {e}", secure.name))
            })?;
        }
    }
    sim_mut(state)?.addons.secure_libraries.insert(key);
    Ok(())
}
