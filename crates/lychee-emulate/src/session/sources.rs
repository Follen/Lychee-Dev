use super::*;
use std::{fs, io};

fn toc_files(root: &Path) -> io::Result<Vec<String>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if let Some(name) = entry.file_name().to_str()
            && name.to_ascii_lowercase().ends_with(".toc")
            && !entry.file_type()?.is_dir()
        {
            files.push(name.to_string());
        }
    }
    files.sort();
    Ok(files)
}

pub fn resolve_logical_addon_name(
    addon_dir: &Path,
    toc_path: &Path,
) -> std::result::Result<String, String> {
    let folder = addon_dir
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("invalid addon folder")?;
    let stem = toc_path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("invalid TOC basename")?;
    let stem = stem
        .rsplit_once(['_', '-'])
        .filter(|(_, suffix)| {
            [
                "Mainline",
                "Standard",
                "Mists",
                "MOP",
                "Wrath",
                "Titan",
                "TBC",
                "Anniversary",
                "Vanilla",
                "Era",
                "Classic",
                "Forever",
                "Camelot",
            ]
            .iter()
            .any(|v| suffix.eq_ignore_ascii_case(v))
        })
        .map_or(stem, |(base, _)| base);
    if stem.eq_ignore_ascii_case(folder) {
        return Ok(folder.into());
    }
    let files = toc_files(addon_dir).map_err(|e| e.to_string())?;
    if let [only] = files.as_slice()
        && toc_path.file_name().is_some_and(|n| n == only.as_str())
        && !stem.is_empty()
    {
        return Ok(stem.into());
    }
    Err(format!(
        "ambiguous logical addon name for {}",
        toc_path.display()
    ))
}

#[derive(Default)]
pub(super) struct DirectorySource {
    base: Option<Arc<dyn SourceLayer>>,
    pub(super) name: String,
    toc: String,
    loose_files: std::collections::BTreeSet<String>,
    files: BTreeMap<String, (String, Arc<[u8]>)>,
}

impl DirectorySource {
    pub(super) fn mount(
        base: Arc<dyn SourceLayer>,
        dir: &Path,
        toc: Option<&Path>,
        profile: &RuntimeProfile,
    ) -> Result<(Self, PathBuf), SessionError> {
        let input = dir.canonicalize()?;
        let (root, toc) = if input.is_file() {
            (
                input
                    .parent()
                    .ok_or_else(|| SessionError::Toc("invalid manifest path".into()))?
                    .to_owned(),
                toc.or(Some(input.as_path())),
            )
        } else {
            (input.clone(), toc)
        };
        let path = match toc {
            Some(toc) if toc.components().count() == 1 => root.join(toc),
            Some(toc) => toc.to_path_buf(),
            None => {
                use lychee_wow_lua::{
                    encoding::Document,
                    toc::{choose_toc, parse_toc},
                };
                let folder = root
                    .file_name()
                    .and_then(|p| p.to_str())
                    .ok_or_else(|| SessionError::Toc("invalid addon folder".into()))?;
                let mut manifests = BTreeMap::new();
                for file in toc_files(&root)? {
                    let path = root.join(&file);
                    lychee_core::reject_symlink_or_reparse(&path)?;
                    manifests.insert(
                        format!("{folder}/{file}"),
                        parse_toc(&Document::new(fs::read(path)?)).interfaces,
                    );
                }
                let spec = lychee_core::resolve_channel(profile.channel.as_str())
                    .map_err(|e| SessionError::Toc(e.to_string()))?;
                let chosen = choose_toc(
                    manifests.keys().map(String::as_str),
                    None,
                    spec.source_family,
                    &[profile.interface_version],
                    |p| manifests[p].clone(),
                )
                .map_err(|e| SessionError::Toc(e.into()))?;
                root.join(chosen.rsplit('/').next().unwrap())
            }
        }
        .canonicalize()?;
        if path.parent() != Some(root.as_path()) {
            return Err(SessionError::Toc("manifest outside addon root".into()));
        }
        let name = resolve_logical_addon_name(&root, &path).map_err(SessionError::Toc)?;
        let prefix = format!("Interface/AddOns/{name}/");
        let mut files = BTreeMap::new();
        let mut loose_files = std::collections::BTreeSet::new();
        let mut pending = vec![root.clone()];
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                if entry.file_name() == ".git" {
                    continue;
                }
                let file = entry.path();
                let meta = lychee_core::reject_symlink_or_reparse(&file)?;
                if meta.is_dir() {
                    pending.push(file);
                    continue;
                }
                let rel = file
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let key = format!("{prefix}{rel}");
                let folded = key.to_ascii_lowercase();
                if !loose_files.insert(folded.clone()) {
                    return Err(SessionError::Toc(format!("ambiguous source path {rel}")));
                }
                if !file.extension().is_some_and(|ext| {
                    ["lua", "toc", "xml"]
                        .iter()
                        .any(|s| ext.eq_ignore_ascii_case(s))
                }) {
                    continue;
                }
                files.insert(folded, (key, fs::read(&file)?.into()));
            }
        }
        let toc = format!("{prefix}{}", path.file_name().unwrap().to_string_lossy());
        Ok((
            Self {
                base: Some(base),
                name,
                toc,
                files,
                loose_files,
            },
            path,
        ))
    }
}
impl SourceLayer for DirectorySource {
    fn list_addon_dirs(&self, origin: SourceOrigin) -> Vec<String> {
        let mut dirs = self
            .base
            .as_ref()
            .map_or_else(Vec::new, |b| b.list_addon_dirs(origin));
        if origin == SourceOrigin::Addon && !self.name.is_empty() {
            dirs.push(self.name.clone());
        }
        dirs
    }
    fn list_addon_tocs(&self, origin: SourceOrigin, folder: &str) -> Vec<String> {
        if origin == SourceOrigin::Addon && self.name == folder {
            return vec![self.toc.clone()];
        }
        self.base
            .as_ref()
            .map_or_else(Vec::new, |b| b.list_addon_tocs(origin, folder))
    }
    fn contains_loose_file(&self, path: &str) -> bool {
        self.loose_files.contains(&path.to_ascii_lowercase())
            || self
                .base
                .as_ref()
                .is_some_and(|base| base.contains_loose_file(path))
    }
    fn resolve_case_insensitive(&self, origin: SourceOrigin, path: &str) -> Option<String> {
        if origin == SourceOrigin::Addon
            && let Some((key, _)) = self.files.get(&path.to_ascii_lowercase())
        {
            return Some(key.clone());
        }
        self.base.as_ref()?.resolve_case_insensitive(origin, path)
    }
    fn read_file(&self, origin: SourceOrigin, path: &str) -> Option<Arc<[u8]>> {
        if origin == SourceOrigin::Addon
            && let Some((_, v)) = self.files.get(&path.to_ascii_lowercase())
        {
            return Some(v.clone());
        }
        self.base.as_ref()?.read_file(origin, path)
    }
    fn layer_digest(&self) -> String {
        let mut hash = blake3::Hasher::new();
        if let Some(base) = &self.base {
            hash.update(base.layer_digest().as_bytes());
        }
        for (path, bytes) in self.files.values() {
            hash.update(path.as_bytes());
            hash.update(&[0]);
            hash.update(bytes);
        }
        hash.finalize().to_hex().to_string()
    }
}
