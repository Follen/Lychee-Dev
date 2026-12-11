// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/saved_variables.rs, GPL-3.0-only).
mod parse;
mod serialize;
use crate::lua_api::methods::{table_get, table_set};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

/// Account and character images belong to this emulated session.
#[derive(Clone, Default)]
pub struct SavedVariables {
    images: BTreeMap<(String, bool), SavedImage>,
}

#[derive(Clone)]
struct SavedImage {
    // The lookup key is case-insensitive; keep the original spelling for disk.
    addon: String,
    source: String,
}

impl SavedVariables {
    pub fn import(&mut self, addon: &str, character: bool, source: String) {
        self.images
            .entry((addon.to_ascii_lowercase(), character))
            .or_insert_with(|| SavedImage {
                addon: addon.to_owned(),
                source: String::new(),
            })
            .source = source;
    }

    pub fn image(&self, addon: &str, character: bool) -> Option<&str> {
        self.images
            .get(&(addon.to_ascii_lowercase(), character))
            .map(|image| image.source.as_str())
    }

    /// Iterate over addon names, character scope, and their saved Lua images.
    pub fn iter(&self) -> impl Iterator<Item = (&str, bool, &str)> {
        self.images.iter().map(|((_, character), image)| {
            (image.addon.as_str(), *character, image.source.as_str())
        })
    }

    /// Resolve a store outside game installations without traversing linked directories.
    pub fn validate_dir(dir: &Path) -> io::Result<PathBuf> {
        use lychee_core::{detected_game_roots, safe_output_path};
        let absolute = std::path::absolute(dir)?;
        for ancestor in absolute.ancestors().collect::<Vec<_>>().into_iter().rev() {
            check_unlinked(ancestor)?;
        }
        let invalid = |err| io::Error::new(io::ErrorKind::InvalidInput, err);
        let roots = detected_game_roots(dir).map_err(invalid)?;
        safe_output_path(dir, &roots).map_err(invalid)
    }

    /// Import account and character files. A missing directory is an empty store.
    pub fn load_from_dir(&mut self, dir: &Path) -> io::Result<usize> {
        let base = Self::validate_dir(dir)?;
        let mut loaded = Vec::new();
        for (folder, character) in [(base.clone(), false), (base.join("character"), true)] {
            if character {
                Self::validate_dir(&folder)?;
            }
            let entries = match fs::read_dir(&folder) {
                Ok(entries) => entries,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) if character && e.kind() == io::ErrorKind::NotADirectory => continue,
                Err(e) => return Err(e),
            };
            for entry in entries {
                let path = entry?.path();
                if path.extension().is_none_or(|ext| ext != "lua")
                    || !lychee_core::reject_symlink_or_reparse(&path)?.is_file()
                {
                    continue;
                }
                let name = path.file_stem().and_then(|n| n.to_str()).unwrap_or("");
                validate_name(name)?;
                loaded.push((name.to_owned(), character, read_lua_text(&path)?));
            }
        }
        let count = loaded.len();
        for (name, character, source) in loaded {
            self.import(&name, character, source);
        }
        Ok(count)
    }

    /// Import WoW account and character images without opening any file for writing.
    pub fn load_from_wtf_readonly(
        &mut self,
        account_sv_dir: &Path,
        char_sv_dir: Option<&Path>,
    ) -> io::Result<usize> {
        let mut loaded = Vec::new();
        for (dir, character) in [(Some(account_sv_dir), false), (char_sv_dir, true)] {
            let Some(dir) = dir else { continue };
            let absolute = std::path::absolute(dir)?;
            for ancestor in absolute.ancestors() {
                check_unlinked(ancestor)?;
            }
            let entries = match fs::read_dir(dir) {
                Ok(entries) => entries,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            for entry in entries {
                let path = entry?.path();
                if !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("lua"))
                    || !lychee_core::reject_symlink_or_reparse(&path)?.is_file()
                {
                    continue;
                }
                let name = path.file_stem().and_then(|n| n.to_str()).unwrap_or("");
                validate_name(name)?;
                loaded.push((name.to_owned(), character, read_lua_text(&path)?));
            }
        }
        let count = loaded.len();
        for (name, character, source) in loaded {
            self.import(&name, character, source);
        }
        Ok(count)
    }

    /// Atomically replace each non-empty image in its account or character directory.
    pub fn save_to_dir(&self, dir: &Path) -> io::Result<usize> {
        if lychee_core::is_read_only_mode() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "file writes are disabled",
            ));
        }
        let base = Self::validate_dir(dir)?;
        let character_dir = base.join("character");
        if self
            .iter()
            .any(|(_, character, source)| character && !source.is_empty())
        {
            Self::validate_dir(&character_dir)?;
        }
        let mut outputs = Vec::new();
        for (name, character, source) in self.iter() {
            validate_name(name)?;
            if source.is_empty() {
                continue;
            }
            let folder = if character { &character_dir } else { &base };
            let path = folder.join(format!("{name}.lua"));
            // Validate reserved Windows filenames as well as the directory's own name.
            lychee_core::safe_output_path(&path, &[])
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
            check_unlinked(&path)?;
            outputs.push((folder, path, source));
        }
        for (folder, path, source) in &outputs {
            fs::create_dir_all(folder)?;
            let tmp = path.with_extension(format!("lua.tmp.{}", std::process::id()));
            let mut file = fs::File::create_new(&tmp)?;
            let result = file
                .write_all(source.as_bytes())
                .and_then(|()| file.sync_all());
            drop(file);
            if let Err(e) = result.and_then(|()| fs::rename(&tmp, path)) {
                let _ = fs::remove_file(tmp);
                return Err(e);
            }
        }
        Ok(outputs.len())
    }

    pub(crate) fn restore(
        state: &mut LuaState,
        source: &str,
        declared: &[String],
    ) -> LuaResult<()> {
        let assignments = parse::parse_saved_variables_file_with_cache(state, source, None)
            .map_err(|e| runtime_error(&e))?;
        let globals = Val::Table(state.global);
        for (name, value) in assignments {
            if declared.contains(&name)
                && !matches!(
                    name.as_str(),
                    "A_Admin" | "secretwrap" | "secretunwrap" | "_G"
                )
            {
                table_set(state, globals, &name, value);
            }
        }
        Ok(())
    }

    pub(crate) fn encode(state: &mut LuaState, names: &[String]) -> LuaResult<String> {
        let mut image = String::new();
        for name in names {
            let value = table_get(state, Val::Table(state.global), name);
            serialize::serialize_assignment(&mut image, state, name, value)
                .map_err(|e| runtime_error(&e))?;
        }
        Ok(image)
    }

    /// Encode declared SavedVariables for UI reload, matching Wow.exe by omitting
    /// non-serializable values (functions, userdata, cycles, deep nesting) instead
    /// of aborting the reload.
    pub(crate) fn encode_lossy(state: &mut LuaState, names: &[String]) -> String {
        let mut image = String::new();
        for name in names {
            let value = table_get(state, Val::Table(state.global), name);
            if matches!(value, Val::Nil) {
                continue;
            }
            serialize::serialize_assignment_lossy(&mut image, state, name, value);
        }
        image
    }
}

fn read_lua_text(path: &Path) -> io::Result<String> {
    let bytes = fs::read(path)?;
    let mut text = String::from_utf8(bytes)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned());
    if text.starts_with('\u{feff}') {
        text.remove(0);
    }
    Ok(text)
}

fn check_unlinked(path: &Path) -> io::Result<()> {
    match lychee_core::reject_symlink_or_reparse(path) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn validate_name(name: &str) -> io::Result<()> {
    if name.is_empty()
        || name == "."
        || name.contains("..")
        || name.contains(['/', '\\', ':', '\0'])
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid SavedVariables addon name {name:?}"),
        ));
    }
    Ok(())
}
