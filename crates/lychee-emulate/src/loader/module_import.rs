// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/loader/module_import.rs, GPL-3.0-only).
//! Pure module-name resolution for Forever's already-loaded module imports.
//!
//! Paths contain addon-relative components, including the module's file stem.
//! Registry existence, file loading, and return-value storage belong to the caller.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ModuleIdentity {
    pub addon: String,
    pub path: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImportError {
    NoModule,
    RelativeOutsideAddon,
    MissingDirectDependency,
}

impl fmt::Display for ImportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NoModule => "Invalid import: No module with that name exists",
            Self::RelativeOutsideAddon => {
                "Invalid import: Relative imports may only be used within the same addon"
            }
            Self::MissingDirectDependency => {
                "Invalid import: Modules from other addons may only be imported if the calling addon has a direct dependency on the addon being imported"
            }
        })
    }
}

impl std::error::Error for ImportError {}

/// Resolve a logical import; `direct_deps` contains required and optional names.
///
/// Dynamic callers have no addon identity and may import absolute names without
/// a dependency. Relative imports without an origin use the relative-import
/// error: this is explicit simulator policy for a case unspecified by the Wiki.
pub(crate) fn resolve_import(
    request: &str,
    caller: Option<&ModuleIdentity>,
    direct_deps: &[String],
) -> Result<ModuleIdentity, ImportError> {
    let suffix = request.trim_start_matches('.');
    let leading_dots = request.len() - suffix.len();
    let components = split_components(suffix)?;
    if leading_dots == 0 {
        return resolve_absolute(&components, caller, direct_deps);
    }
    resolve_relative(&components, caller, leading_dots - 1)
}

fn split_components(path: &str) -> Result<Vec<&str>, ImportError> {
    let components: Vec<_> = path.split('.').collect();
    let malformed = components.iter().any(|component| {
        component.is_empty()
            || component
                .chars()
                .any(|character| character.is_control() || matches!(character, '/' | '\\'))
    });
    if malformed {
        return Err(ImportError::NoModule);
    }
    Ok(components)
}

fn resolve_absolute(
    components: &[&str],
    caller: Option<&ModuleIdentity>,
    direct_deps: &[String],
) -> Result<ModuleIdentity, ImportError> {
    let (addon, path) = components.split_first().ok_or(ImportError::NoModule)?;
    if path.is_empty() {
        return Err(ImportError::NoModule);
    }
    if let Some(caller) = caller {
        let same_addon = caller.addon.eq_ignore_ascii_case(addon);
        let declared = direct_deps
            .iter()
            .any(|dep| dep.eq_ignore_ascii_case(addon));
        if !same_addon && !declared {
            return Err(ImportError::MissingDirectDependency);
        }
    }
    Ok(ModuleIdentity {
        addon: (*addon).to_owned(),
        path: path.iter().map(|part| (*part).to_owned()).collect(),
    })
}

fn resolve_relative(
    components: &[&str],
    caller: Option<&ModuleIdentity>,
    parent_steps: usize,
) -> Result<ModuleIdentity, ImportError> {
    let caller = caller.ok_or(ImportError::RelativeOutsideAddon)?;
    let directory_len = caller
        .path
        .len()
        .checked_sub(1)
        .ok_or(ImportError::RelativeOutsideAddon)?;
    let retained_len = directory_len
        .checked_sub(parent_steps)
        .ok_or(ImportError::RelativeOutsideAddon)?;
    let path = caller.path[..retained_len]
        .iter()
        .cloned()
        .chain(components.iter().map(|part| (*part).to_owned()))
        .collect();
    Ok(ModuleIdentity {
        addon: caller.addon.clone(),
        path,
    })
}
