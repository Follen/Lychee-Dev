// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_ui_file_asset.rs, GPL-3.0-only).
use crate::{
    bridge::{IntoStack, stack_val},
    lua_api::{methods::val_to_string, sim},
};
use lychee_lua_vm::{
    LuaResult, Val, runtime_error, table_security::unwrap_secret, vm::state::LuaState,
};

enum Asset {
    Id(Option<u32>),
    Path(String),
}

impl Asset {
    fn argument(s: &LuaState) -> LuaResult<Self> {
        let input = unwrap_secret(s, stack_val(s, 1))?;
        for extra in s.stack.iter().take(s.top).skip(s.base + 1) {
            unwrap_secret(s, *extra)?;
        }
        match input {
            Val::Num(n) => Ok(Self::Id(
                ((1.0..=f64::from(u32::MAX)).contains(&n) && n.fract() == 0.0).then_some(n as u32),
            )),
            Val::Str(_) => Ok(Self::Path(
                val_to_string(s, input)
                    .unwrap_or_default()
                    .replace('\\', "/"),
            )),
            _ => Err(runtime_error("expected a FileDataID or file path")),
        }
    }

    fn file_id(&self, s: &crate::SimState) -> Option<u32> {
        match self {
            Self::Id(id) => *id,
            Self::Path(path) => s.data_provider.asset_file_id(path),
        }
    }

    fn exists(&self, s: &crate::SimState, loose_only: bool) -> bool {
        let Self::Path(path) = self else {
            return !loose_only
                && self
                    .file_id(s)
                    .is_some_and(|id| s.data_provider.has_asset_file_id(id));
        };
        if path
            .split('/')
            .any(|part| matches!(part, "" | "." | "..") || part.contains([':', '\0']))
        {
            return false;
        }
        let known = |candidate: &str| {
            let loose = candidate
                .get(.."Interface/AddOns/".len())
                .is_some_and(|p| p.eq_ignore_ascii_case("Interface/AddOns/"))
                && s.source.contains_loose_file(candidate);
            loose
                || (!loose_only
                    && s.data_provider
                        .asset_file_id(candidate)
                        .is_some_and(|id| s.data_provider.has_asset_file_id(id)))
        };
        if known(path) {
            return true;
        }
        let retry = std::path::Path::new(path).with_extension("blp");
        retry
            .to_str()
            .is_some_and(|retry| !path.eq_ignore_ascii_case(retry) && known(retry))
    }
}

pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_UIFileAsset",
        &[
            ("GetFileID", |s| {
                let id = Asset::argument(s)?.file_id(&*sim(s)?);
                id.into_stack(s)
            }),
            ("IsKnownFile", |s| {
                let known = Asset::argument(s)?.exists(&*sim(s)?, false);
                known.into_stack(s)
            }),
            ("IsLooseFile", |s| {
                let loose = Asset::argument(s)?.exists(&*sim(s)?, true);
                loose.into_stack(s)
            }),
        ],
    )
}
