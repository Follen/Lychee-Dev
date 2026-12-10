use super::{CliError, Result};
use clap::Args;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Default, Args, Deserialize, Serialize, JsonSchema)]
pub(super) struct WtfImport {
    /// Read WoW SavedVariables from a channel, WTF, Account, account, character, or SavedVariables directory before applying --saved-vars.
    #[arg(long, value_name = "PATH")]
    import_wtf: Option<PathBuf>,
    /// Select an account in --import-wtf. Defaults to the most recently modified account with SavedVariables.
    #[arg(long, value_name = "NAME", requires = "import_wtf")]
    wtf_account: Option<String>,
    /// Select Realm/Char or Char in --import-wtf. Defaults to the most recently modified character SavedVariables.
    #[arg(long, value_name = "REALM/CHAR|CHAR", requires = "import_wtf")]
    wtf_character: Option<String>,
}

impl WtfImport {
    pub(super) fn resolve(
        &self,
        output: Option<&Path>,
    ) -> Result<Option<(PathBuf, Option<PathBuf>)>> {
        let Some(path) = &self.import_wtf else {
            if self.wtf_account.is_some() || self.wtf_character.is_some() {
                return Err(CliError::args("WTF selectors require --import-wtf"));
            }
            return Ok(None);
        };
        let dirs = resolve_wtf_saved_vars(
            path,
            self.wtf_account.as_deref(),
            self.wtf_character.as_deref(),
        )?;
        if let Some(output) = output {
            // A copied WTF can lack the install markers used by validate_dir.
            let root = dirs
                .0
                .ancestors()
                .find(|dir| named(dir, "WTF"))
                .unwrap_or(path);
            lychee_core::safe_output_path(output, &[root.to_owned(), dirs.0.clone()])
                .map_err(|e| CliError::args(format!("--saved-vars overlaps --import-wtf: {e}")))?;
        }
        Ok(Some(dirs))
    }
}

fn named(path: &Path, name: &str) -> bool {
    path.file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case(name))
}

fn children(path: &Path) -> Result<Vec<PathBuf>> {
    let mut result = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() && !named(&entry.path(), "SavedVariables") {
            result.push(entry.path());
        }
    }
    Ok(result)
}

fn newest(dirs: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    dirs.into_iter()
        .map(|path| (fs::metadata(&path).and_then(|m| m.modified()).ok(), path))
        .max()
        .map(|(_, path)| path)
}

pub(super) fn resolve_wtf_saved_vars(
    path: &Path,
    account: Option<&str>,
    character: Option<&str>,
) -> Result<(PathBuf, Option<PathBuf>)> {
    // Keep the spelling of linked paths so the read-only importer can reject them.
    let path = std::path::absolute(path)?;
    if !path.is_dir() {
        return Err(CliError::args(format!(
            "missing --import-wtf directory: {}",
            path.display()
        )));
    }
    if named(&path, "SavedVariables") {
        if account.is_some() || character.is_some() {
            return Err(CliError::args(
                "a direct SavedVariables path already selects the import scope",
            ));
        }
        return Ok((path, None));
    }
    let account_root = if path.join("WTF/Account").is_dir() {
        Some(path.join("WTF/Account"))
    } else if named(&path, "WTF") {
        Some(path.join("Account"))
    } else if named(&path, "Account") {
        Some(path.clone())
    } else {
        None
    };
    let direct_char = path
        .ancestors()
        .nth(3)
        .is_some_and(|dir| named(dir, "Account"));
    let acct = if let Some(root) = account_root {
        let mut accounts = children(&root)?;
        if let Some(name) = account {
            accounts.retain(|dir| named(dir, name));
        }
        match accounts.as_slice() {
            [only] => only.clone(),
            _ => newest(
                accounts
                    .into_iter()
                    .filter(|dir| dir.join("SavedVariables").is_dir()),
            )
            .ok_or_else(|| CliError::args(format!("no matching account in {}", root.display())))?,
        }
    } else if direct_char {
        path.ancestors().nth(2).unwrap().to_owned()
    } else {
        path.clone()
    };
    if account.is_some_and(|name| !named(&acct, name)) {
        return Err(CliError::args(
            "--wtf-account conflicts with the selected path",
        ));
    }
    let account_sv = acct.join("SavedVariables");
    if !account_sv.is_dir() && !acct.parent().is_some_and(|p| named(p, "Account")) {
        return Err(CliError::args(format!(
            "missing account SavedVariables: {}",
            account_sv.display()
        )));
    }
    let (realm, name) = character.map_or((None, None), |selector| {
        match selector.split_once(['/', '\\']) {
            Some((r, n)) => (Some(r), Some(n)),
            None => (None, Some(selector)),
        }
    });
    let matches = |p: &Path| {
        name.is_none_or(|n| named(p, n))
            && realm.is_none_or(|r| p.parent().is_some_and(|parent| named(parent, r)))
    };
    let mut chars = Vec::new();
    if direct_char {
        if matches(&path) && path.join("SavedVariables").is_dir() {
            chars.push(path.join("SavedVariables"));
        }
    } else {
        for realm_dir in children(&acct)?
            .into_iter()
            .filter(|p| realm.is_none_or(|r| named(p, r)))
        {
            for char_dir in children(&realm_dir)? {
                let sv = char_dir.join("SavedVariables");
                if matches(&char_dir) && sv.is_dir() {
                    chars.push(sv);
                }
            }
        }
    }
    let char_sv = newest(chars);
    if char_sv.is_none() && (character.is_some() || direct_char) {
        return Err(CliError::args(
            "no matching character SavedVariables in the selected account",
        ));
    }
    Ok((account_sv, char_sv))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::BTreeMap,
        time::{Duration, SystemTime},
    };

    fn snapshot(root: &Path) -> BTreeMap<PathBuf, (SystemTime, Vec<u8>)> {
        let mut files = BTreeMap::new();
        for entry in fs::read_dir(root).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if path.is_dir() {
                files.extend(snapshot(&path));
            }
            let bytes = if path.is_file() {
                fs::read(&path).unwrap()
            } else {
                Vec::new()
            };
            let modified = fs::metadata(&path).unwrap().modified().unwrap();
            files.insert(path, (modified, bytes));
        }
        files
    }

    #[test]
    fn only_account_can_have_character_images_before_any_account_images() {
        let temp = tempfile::tempdir().unwrap();
        let acct = temp.path().join("WTF/Account/Demo");
        let character = acct.join("Realm/Hero/SavedVariables");
        fs::create_dir_all(&character).unwrap();
        let (account, toon) = resolve_wtf_saved_vars(temp.path(), None, None).unwrap();
        assert_eq!(account, acct.join("SavedVariables"));
        assert_eq!(toon, Some(character));
        assert!(!account.exists());
    }

    #[test]
    fn layouts_select_matching_scopes_without_changing_sources() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("WTF/Account");
        let acct = root.join("First");
        let toon = acct.join("Realm/Hero");
        let a = acct.join("SavedVariables");
        let c = toon.join("SavedVariables");
        for dir in [
            &a,
            &c,
            &root.join("Second/SavedVariables"),
            &acct.join("Another/Hero/SavedVariables"),
        ] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("Demo.lua"), "DB = 1").unwrap();
        }
        fn stamp(dir: &Path, hours: u64) {
            let mut open = fs::OpenOptions::new();
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                open.access_mode(0x100).custom_flags(0x02000000); // FILE_WRITE_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS
            }
            open.read(true)
                .open(dir)
                .unwrap()
                .set_modified(
                    SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + hours * 3600),
                )
                .unwrap();
        }
        stamp(&root.join("Second"), 0);
        stamp(&acct, 1);
        stamp(&acct.join("Another/Hero/SavedVariables"), 0);
        stamp(&c, 1);
        let before = snapshot(temp.path());
        for path in [temp.path(), root.parent().unwrap(), &root, &acct, &toon] {
            assert_eq!(
                resolve_wtf_saved_vars(path, Some("first"), Some("realm/Hero")).unwrap(),
                (a.clone(), Some(c.clone()))
            );
        }
        assert_eq!(
            resolve_wtf_saved_vars(&a, None, None).unwrap(),
            (a.clone(), None)
        );
        assert!(resolve_wtf_saved_vars(&root, Some("../Second"), None).is_err());
        assert!(resolve_wtf_saved_vars(&acct, None, Some("../Hero")).is_err());
        assert_eq!(
            resolve_wtf_saved_vars(&root, None, None).unwrap(),
            (a.clone(), Some(c.clone()))
        );
        assert_eq!(
            resolve_wtf_saved_vars(&acct, None, Some("Hero")).unwrap().1,
            Some(c)
        );
        let mut store = lychee_emulate::saved_vars::SavedVariables::default();
        let (account, character) = resolve_wtf_saved_vars(&root, None, None).unwrap();
        assert_eq!(
            store
                .load_from_wtf_readonly(&account, character.as_deref())
                .unwrap(),
            2
        );
        assert_eq!(before, snapshot(temp.path()));
    }
}
