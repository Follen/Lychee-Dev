use lychee_emulate::session::resolve_logical_addon_name;
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use crate::error::{CliError, Result};
use lychee_core::ChannelSpec;
use lychee_emulate::{
    AlignmentLevel, ApiCatalogOverlay, RuntimeProfile, SourceLayer, SourceOrigin, SourceReadError,
};
use lychee_source::index::SnapshotFile;
use lychee_wow_lua::{
    encoding::Document,
    toc::{choose_toc, parse_toc},
};
use serde::Deserialize;

const ADDONS: &str = "Interface/AddOns/";

fn without_prefix<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    s.get(..prefix.len())?
        .eq_ignore_ascii_case(prefix)
        .then(|| &s[prefix.len()..])
}

pub(super) fn relative_path(path: &str) -> std::result::Result<String, SourceReadError> {
    normalize(path).map(Cow::into_owned)
}

fn normalize(path: &str) -> std::result::Result<Cow<'_, str>, SourceReadError> {
    let normalized = if path.contains('\\') {
        Cow::Owned(path.replace('\\', "/"))
    } else {
        Cow::Borrowed(path)
    };
    for part in normalized.split('/') {
        if part.is_empty()
            || part.ends_with(['.', ' '])
            || part.contains([':', '\0', '*', '?', '<', '>', '|', '"'])
            || part.bytes().any(|b| b < 32)
        {
            return Err(SourceReadError::OutOfBounds(path.into()));
        }
    }
    Ok(normalized)
}

fn io_error(err: io::Error) -> SourceReadError {
    match err.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => SourceReadError::NotFound,
        _ => SourceReadError::Io(err.to_string()),
    }
}

pub(super) fn contained(root: &Path, path: &Path) -> std::result::Result<PathBuf, SourceReadError> {
    let canonical = path.canonicalize().map_err(io_error)?;
    canonical
        .starts_with(root)
        .then_some(canonical)
        .ok_or_else(|| SourceReadError::OutOfBounds(path.display().to_string()))
}

/// Resolve the actual directory entry at each step, including on case-sensitive NTFS directories.
#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
pub(super) fn disk_file(root: &Path, rel: &str) -> std::result::Result<PathBuf, SourceReadError> {
    let rel = relative_path(rel)?;
    let mut path = root.to_owned();
    for part in rel.split('/') {
        let mut matches = Vec::new();
        for entry in fs::read_dir(&path).map_err(io_error)? {
            let name = entry.map_err(io_error)?.file_name();
            let Some(name) = name.to_str() else { continue };
            if name == part {
                matches.clear();
                matches.push(name.to_string());
                break;
            }
            if name.eq_ignore_ascii_case(part) {
                matches.push(name.to_string());
            }
        }
        match matches.as_slice() {
            [name] => path = contained(root, &path.join(name))?,
            [] => return Err(SourceReadError::NotFound),
            _ => {
                matches.sort();
                return Err(SourceReadError::Ambiguous(matches));
            }
        }
    }
    path.is_file()
        .then_some(path)
        .ok_or(SourceReadError::NotFound)
}

#[derive(Default)]
struct PathIndex {
    folded: HashMap<String, Vec<String>>,
    tocs: BTreeMap<String, Vec<String>>,
}

impl PathIndex {
    fn record_folder(&mut self, path: &str) {
        if let Some((folder, file)) = without_prefix(path, ADDONS).and_then(|p| p.split_once('/')) {
            if !file.contains('/')
                && file
                    .as_bytes()
                    .last_chunk::<4>()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(b".toc"))
            {
                self.tocs
                    .entry(folder.into())
                    .or_default()
                    .push(path.to_owned());
            } else if !self.tocs.contains_key(folder) {
                self.tocs.insert(folder.into(), Vec::new());
            }
        }
    }

    fn insert(&mut self, path: &str) {
        self.record_folder(path);
        self.folded
            .entry(path.to_ascii_lowercase())
            .or_default()
            .push(path.into());
    }

    fn resolve(&self, path: &str) -> std::result::Result<&str, SourceReadError> {
        let names = self
            .folded
            .get(&path.to_ascii_lowercase())
            .ok_or(SourceReadError::NotFound)?;
        if let [only] = names.as_slice() {
            return Ok(only);
        }
        names
            .iter()
            .find(|n| n.as_str() == path)
            .map(String::as_str)
            .ok_or_else(|| SourceReadError::Ambiguous(names.clone()))
    }

    fn tocs(&self, folder: &str) -> Vec<String> {
        if let Some(files) = self.tocs.get(folder) {
            return files.clone();
        }
        let mut matches = self
            .tocs
            .iter()
            .filter(|(f, _)| f.eq_ignore_ascii_case(folder));
        match (matches.next(), matches.next()) {
            (Some((_, files)), None) => files.clone(),
            _ => Vec::new(),
        }
    }
}

#[derive(Deserialize)]
struct Registry {
    version: u32,
    snapshots: BTreeMap<String, Binding>,
}

#[derive(Deserialize)]
struct Binding {
    file: String,
    commit: String,
    source_ref: String,
}

pub(super) struct MountedAddon {
    pub root: PathBuf,
    pub toc: PathBuf,
    pub name: String,
    digest: blake3::Hash,
    source_files: HashMap<String, Arc<[u8]>>,
}

#[derive(Default)]
pub(super) struct SnapshotSourceLayer {
    channel: Option<ChannelSpec>,
    snapshot: Option<Arc<SnapshotFile>>,
    blizzard: Arc<PathIndex>,
    blizzard_paths: Arc<OnceLock<PathIndex>>,
    addons: Vec<MountedAddon>,
    user_index: PathIndex,
    catalog: OnceLock<Arc<ApiCatalogOverlay>>,
}

impl SnapshotSourceLayer {
    pub fn open(cache: &Path, spec: &ChannelSpec) -> Result<Self> {
        let mut layer = Self {
            channel: Some(*spec),
            ..Self::default()
        };
        let bytes = match fs::read(cache.join("gc-roots.json")) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(layer),
            Err(e) => return Err(e.into()),
        };
        let roots: Registry = serde_json::from_slice(&bytes)
            .map_err(|e| CliError::protocol(format!("invalid gc-roots.json: {e}")))?;
        if roots.version != 1 {
            return Err(CliError::protocol("unsupported gc-roots.json version"));
        }
        let Some(binding) = roots
            .snapshots
            .get(&format!("channel:{}", spec.id.as_str()))
        else {
            return Ok(layer);
        };
        if binding
            .source_ref
            .strip_prefix("refs/heads/")
            .unwrap_or(&binding.source_ref)
            != spec.source_ref
            || binding.commit.is_empty()
            || !binding.file.ends_with(".lycsrc")
            || relative_path(&binding.file).is_err()
            || binding.file.contains(['/', '\\'])
        {
            return Err(CliError::protocol(format!(
                "invalid snapshot binding for {}",
                spec.id.as_str()
            )));
        }
        let root = cache.canonicalize()?;
        let dir = root.join("snapshots");
        lychee_core::reject_symlink_or_reparse(&dir)?;
        let path = contained(&dir, &dir.join(&binding.file)).map_err(source_error)?;
        let snapshot = SnapshotFile::open(&path)?;
        if snapshot.commit() != binding.commit {
            return Err(CliError::protocol(format!(
                "snapshot commit mismatch for {}",
                spec.id.as_str()
            )));
        }
        let mut index = PathIndex::default();
        for (path, _) in snapshot.iter_files() {
            index.record_folder(path);
        }
        layer.blizzard = Arc::new(index);
        layer.snapshot = Some(Arc::new(snapshot));
        Ok(layer)
    }

    pub fn snapshot_commit(&self) -> Option<&str> {
        self.snapshot.as_deref().map(SnapshotFile::commit)
    }

    /// Cache only derived Blizzard metadata. Mounted addon files always come from their sources.
    pub(super) fn prepared_catalog(
        &self,
        cache_dir: &Path,
        profile: &RuntimeProfile,
        prepare: bool,
    ) -> Result<bool> {
        let Some(commit) = self.snapshot_commit() else {
            return Ok(false);
        };
        let identity = format!(
            "api-catalog-v1/{}/{}/{}/{}",
            profile.channel.as_str(),
            profile.locale,
            commit,
            profile.interface_version
        );
        let key = blake3::hash(identity.as_bytes());
        let path = cache_dir.join(format!("catalog-{}.bin", key.to_hex()));
        if let Ok(bytes) = fs::read(&path)
            && let Some((digest, payload)) = bytes.split_at_checked(32)
            && blake3::keyed_hash(key.as_bytes(), payload).as_bytes() == digest
            && let Ok(catalog) = serde_json::from_slice::<ApiCatalogOverlay>(payload)
        {
            self.catalog.get_or_init(|| Arc::new(catalog));
            return Ok(true);
        }
        if !prepare {
            return Ok(false);
        }
        let Some(catalog) = self.api_catalog() else {
            return Ok(false);
        };
        let payload = serde_json::to_vec(catalog.as_ref()).map_err(io::Error::other)?;
        let digest = blake3::keyed_hash(key.as_bytes(), &payload);
        let safe = lychee_core::safe_output_path(&path, &lychee_core::detected_game_roots(&path)?)?;
        lychee_core::replace_output(&safe, |writer| -> io::Result<()> {
            use std::io::Write;
            writer.write_all(digest.as_bytes())?;
            writer.write_all(&payload)
        })?;
        Ok(true)
    }

    pub fn profile(
        &self,
        spec: &ChannelSpec,
        locale: &str,
        installed: Option<&str>,
    ) -> RuntimeProfile {
        let version = self
            .read_file(SourceOrigin::Blizzard, "version.txt")
            .and_then(|b| {
                parse_build(
                    std::str::from_utf8(&b)
                        .ok()?
                        .trim_start_matches('\u{feff}')
                        .trim(),
                )
            });
        let installed = installed.and_then(parse_build);
        let tocs = self.blizzard.tocs("Blizzard_FrameXML");
        let declared = |path: &str| {
            self.snapshot
                .as_ref()
                .and_then(|s| s.file(path))
                .map(interfaces)
                .unwrap_or_default()
        };
        let frame_xml = choose_toc(
            tocs.iter().map(String::as_str),
            None,
            spec.source_family,
            spec.interfaces,
            declared,
        )
        .ok()
        .and_then(|path| self.snapshot.as_ref()?.file(path))
        .map(|bytes| parse_toc(&Document::new(bytes.to_vec())));
        let iface = frame_xml.as_ref().and_then(|toc| {
            toc.interfaces
                .iter()
                .copied()
                .find(|&v| spec.source_family.matches_interface(v))
                .or_else(|| toc.interfaces.first().copied())
        });
        let version = version.or_else(|| {
            frame_xml.as_ref()?.headers.iter().find_map(|header| {
                header
                    .key
                    .eq_ignore_ascii_case("Version")
                    .then(|| parse_build(header.value.trim()))
                    .flatten()
            })
        });
        let aligned = version.is_some()
            && version == installed
            && iface.is_none_or(|v| version.as_ref().is_some_and(|b| b.interface == v));
        let build = version.or(installed);
        let interface = iface
            .or_else(|| build.as_ref().map(|v| v.interface))
            .or_else(|| spec.interfaces.first().copied())
            .unwrap_or(0);
        let (version, number) = build.map(|v| (v.version, v.number)).unwrap_or_else(|| {
            (
                format!(
                    "{}.{}.{}",
                    interface / 10000,
                    interface / 100 % 100,
                    interface % 100
                ),
                0,
            )
        });
        RuntimeProfile::from_channel_spec(
            spec,
            version,
            number,
            interface,
            locale,
            if aligned {
                AlignmentLevel::Verified
            } else {
                AlignmentLevel::InterfaceOnly
            },
        )
    }

    pub fn mount(
        &mut self,
        addon: &Path,
        explicit: Option<&Path>,
        spec: &ChannelSpec,
        interface: u32,
    ) -> Result<()> {
        let (root, requested) = if addon.is_file() {
            (
                addon
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(Path::new(".")),
                explicit.or(Some(addon)),
            )
        } else {
            (addon, explicit)
        };
        let root = root.canonicalize()?;
        let candidates = toc_files(&root)?;
        let requested = requested
            .map(|p| {
                let path = if p.components().count() == 1 && !p.exists() {
                    root.join(p)
                } else {
                    p.to_owned()
                };
                contained(&root, &path).map_err(source_error)
            })
            .transpose()?;
        let folder = root
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| CliError::args("invalid addon root"))?;
        let tocs: Vec<_> = candidates.iter().map(|p| format!("{folder}/{p}")).collect();
        let requested_name = requested
            .as_ref()
            .map(|p| {
                if p.parent() != Some(root.as_path()) {
                    return Err(CliError::args("--toc must be in the addon root"));
                }
                p.file_name()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| CliError::args("invalid --toc name"))
            })
            .transpose()?;
        // Validate every candidate before choose_toc can read its interface declarations.
        let mut declared = HashMap::new();
        for (file, key) in candidates.iter().zip(&tocs) {
            let p = contained(&root, &root.join(file)).map_err(source_error)?;
            declared.insert(key.as_str(), interfaces(&fs::read(p)?));
        }
        let selected = choose_toc(
            tocs.iter().map(String::as_str),
            requested_name,
            spec.source_family,
            &[interface],
            |p| declared.get(p).cloned().unwrap_or_default(),
        )
        .map_err(CliError::args)?;
        let toc = root.join(selected.rsplit('/').next().unwrap_or(selected));
        let name = resolve_logical_addon_name(&root, &toc).map_err(CliError::args)?;
        if name.to_ascii_lowercase().starts_with("blizzard_")
            || self
                .blizzard
                .tocs
                .keys()
                .any(|n| n.eq_ignore_ascii_case(&name))
            || self
                .addons
                .iter()
                .any(|a| a.name.eq_ignore_ascii_case(&name))
        {
            return Err(CliError::args(format!(
                "addon name already reserved or mounted: {name}"
            )));
        }
        let mut paths = Vec::new();
        let mut pending = vec![root.clone()];
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let path = entry.path();
                if entry.file_name() == ".git" {
                    continue;
                }
                // Reject reparse directories before descending, including junction loops.
                let meta = lychee_core::reject_symlink_or_reparse(&path)?;
                if meta.is_dir() {
                    pending.push(path);
                } else if meta.is_file() {
                    let rel = path
                        .strip_prefix(&root)
                        .ok()
                        .and_then(Path::to_str)
                        .ok_or_else(|| CliError::args("invalid addon path"))?
                        .replace('\\', "/");
                    relative_path(&rel).map_err(source_error)?;
                    paths.push(rel);
                }
            }
        }
        paths.sort();
        let mut hash = blake3::Hasher::new();
        let mut source_files = HashMap::new();
        for rel in &paths {
            let virtual_path = format!("{ADDONS}{name}/{rel}");
            if ["lua", "xml", "toc"].iter().any(|ext| {
                Path::new(rel)
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case(ext))
            }) {
                hash.update(virtual_path.as_bytes());
                hash.update(&[0]);
                let bytes = fs::read(contained(&root, &root.join(rel)).map_err(source_error)?)?;
                hash.update(blake3::hash(&bytes).as_bytes());
                source_files.insert(rel.clone(), Arc::from(bytes));
            }
        }
        for rel in paths {
            self.user_index.insert(&format!("{ADDONS}{name}/{rel}"));
        }
        self.addons.push(MountedAddon {
            root,
            toc,
            name,
            digest: hash.finalize(),
            source_files,
        });
        Ok(())
    }

    pub fn addon_roots(&self) -> BTreeMap<String, PathBuf> {
        self.addons
            .iter()
            .map(|a| (a.name.clone(), a.root.clone()))
            .collect()
    }

    fn index(&self, origin: SourceOrigin) -> &PathIndex {
        match origin {
            SourceOrigin::Blizzard => &self.blizzard,
            SourceOrigin::Addon => &self.user_index,
        }
    }

    fn resolve<'a>(
        &'a self,
        origin: SourceOrigin,
        path: &'a str,
    ) -> std::result::Result<Cow<'a, str>, SourceReadError> {
        let rel = normalize(path)?;
        match origin {
            SourceOrigin::Addon => {
                let resolved = if without_prefix(&rel, ADDONS).is_some() {
                    self.user_index.resolve(&rel)?
                } else {
                    self.user_index.resolve(&format!("{ADDONS}{rel}"))?
                };
                Ok(Cow::Borrowed(resolved))
            }
            SourceOrigin::Blizzard => {
                let snapshot = self.snapshot.as_ref().ok_or(SourceReadError::NotFound)?;
                if snapshot.file(&rel).is_some() {
                    return Ok(rel);
                }
                let index = self.blizzard_paths.get_or_init(|| {
                    let mut index = PathIndex::default();
                    index.folded.reserve(snapshot.file_count());
                    for (path, _) in snapshot.iter_files() {
                        index
                            .folded
                            .entry(path.to_ascii_lowercase())
                            .or_default()
                            .push(path.into());
                    }
                    index
                });
                index.resolve(&rel).map(Cow::Borrowed)
            }
        }
    }
}

fn interfaces(bytes: &[u8]) -> Vec<u32> {
    parse_toc(&Document::new(bytes.to_vec())).interfaces
}

fn source_error(e: SourceReadError) -> CliError {
    CliError::protocol(format!("invalid source path: {e:?}"))
}

#[derive(PartialEq)]
struct Build {
    version: String,
    number: u32,
    interface: u32,
}

fn parse_build(s: &str) -> Option<Build> {
    let mut parts = s.split('.');
    let mut next = || parts.next()?.parse::<u32>().ok();
    let (major, minor, patch, number) = (next()?, next()?, next()?, next()?);
    if parts.next().is_some() || minor >= 100 || patch >= 100 {
        return None;
    }
    Some(Build {
        version: format!("{major}.{minor}.{patch}"),
        number,
        interface: major.checked_mul(10000)?.checked_add(minor * 100 + patch)?,
    })
}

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

impl SourceLayer for SnapshotSourceLayer {
    fn addon_roots(&self) -> BTreeMap<String, PathBuf> {
        self.addon_roots()
    }
    fn refreshed(&self) -> std::result::Result<Option<Arc<dyn SourceLayer>>, String> {
        let Some(spec) = &self.channel else {
            return Ok(None);
        };
        let mut source = Self {
            channel: self.channel,
            snapshot: self.snapshot.clone(),
            blizzard: self.blizzard.clone(),
            blizzard_paths: self.blizzard_paths.clone(),
            catalog: self.catalog.clone(),
            ..Self::default()
        };
        let interface = source.profile(spec, "enUS", None).interface_version;
        for mount in &self.addons {
            source
                .mount(&mount.root, Some(&mount.toc), spec, interface)
                .map_err(|e| e.message)?;
        }
        Ok(Some(Arc::new(source)))
    }
    fn list_addon_dirs(&self, origin: SourceOrigin) -> Vec<String> {
        self.index(origin).tocs.keys().cloned().collect()
    }
    fn list_addon_tocs(&self, origin: SourceOrigin, folder: &str) -> Vec<String> {
        if origin == SourceOrigin::Addon {
            return self
                .addons
                .iter()
                .find(|a| a.name.eq_ignore_ascii_case(folder))
                .and_then(|a| {
                    Some(format!(
                        "{ADDONS}{}/{}",
                        a.name,
                        a.toc.file_name()?.to_str()?
                    ))
                })
                .into_iter()
                .collect();
        }
        self.index(origin).tocs(folder)
    }
    fn read_file(&self, origin: SourceOrigin, path: &str) -> Option<Arc<[u8]>> {
        self.read_file_checked(origin, path).ok()
    }
    fn resolve_case_insensitive(&self, origin: SourceOrigin, path: &str) -> Option<String> {
        self.resolve(origin, path).ok().map(Cow::into_owned)
    }

    fn read_file_checked(
        &self,
        origin: SourceOrigin,
        path: &str,
    ) -> std::result::Result<Arc<[u8]>, SourceReadError> {
        if origin == SourceOrigin::Blizzard
            && let Some(bytes) = self.snapshot.as_ref().and_then(|s| s.file(path))
        {
            normalize(path)?;
            return Ok(Arc::from(bytes));
        }
        let resolved = self.resolve(origin, path)?;
        match origin {
            SourceOrigin::Blizzard => self
                .snapshot
                .as_ref()
                .and_then(|s| s.file(&resolved))
                .map(Arc::from)
                .ok_or(SourceReadError::NotFound),
            SourceOrigin::Addon => {
                let (name, rel) = resolved[ADDONS.len()..]
                    .split_once('/')
                    .ok_or(SourceReadError::NotFound)?;
                let addon = self
                    .addons
                    .iter()
                    .find(|a| a.name == name)
                    .ok_or(SourceReadError::NotFound)?;
                if let Some(bytes) = addon.source_files.get(rel) {
                    return Ok(bytes.clone());
                }
                let p = contained(&addon.root, &addon.root.join(rel))?;
                fs::read(p).map(Into::into).map_err(io_error)
            }
        }
    }

    fn layer_digest(&self) -> String {
        let mut hash = blake3::Hasher::new();
        if let Some(commit) = self.snapshot_commit() {
            hash.update(commit.as_bytes());
        }
        for a in &self.addons {
            hash.update(a.digest.as_bytes());
        }
        hash.finalize().to_hex().to_string()
    }

    fn api_catalog(&self) -> Option<Arc<ApiCatalogOverlay>> {
        if let Some(cached) = self.catalog.get() {
            return Some(cached.clone());
        }
        let records = self.snapshot.as_ref()?.api().ok()?;
        let mut overlay = ApiCatalogOverlay::default();
        use lychee_wow_lua::api_doc::ApiKind;
        for rec in records {
            match rec.kind {
                ApiKind::Enumeration | ApiKind::Constants => {
                    let groups = if matches!(rec.kind, ApiKind::Enumeration) {
                        &mut overlay.enums
                    } else {
                        &mut overlay.constants
                    };
                    if rec.kind == ApiKind::Enumeration {
                        let meta: BTreeMap<_, _> = ["NumValues", "MinValue", "MaxValue"]
                            .into_iter()
                            .filter_map(|key| {
                                rec.attributes.get(key).map(|v| (key.to_owned(), v.clone()))
                            })
                            .collect();
                        if !meta.is_empty() {
                            groups.insert(format!("{}Meta", rec.name), meta);
                        }
                    }
                    // Documentation groups can carry a product suffix which the game omits.
                    let name = ["_RetailAndClassic", "_Mainline", "_Retail", "_Camelot"]
                        .iter()
                        .find_map(|suffix| rec.name.strip_suffix(suffix))
                        .unwrap_or(&rec.name);
                    let fields = groups.entry(name.to_owned()).or_default();
                    for field in rec.fields {
                        if let Some(v) = field.enum_value.or(field.default) {
                            fields.insert(field.name, v);
                        }
                    }
                }
                ApiKind::Event => {
                    overlay.events.insert(rec.name);
                }
                ApiKind::Function => match rec.namespace {
                    Some(ns) if ns.starts_with("C_") => {
                        overlay.namespaces.entry(ns).or_default().push(rec.name)
                    }
                    None => {
                        overlay.global_functions.insert(rec.name);
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        for methods in overlay.namespaces.values_mut() {
            methods.sort();
            methods.dedup();
        }
        Some(self.catalog.get_or_init(|| Arc::new(overlay)).clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lychee_core::{ChannelCatalog, resolve_channel};
    use lychee_source::index::Snapshot;
    use serde_json::{Value, json};
    use tempfile::tempdir;

    const CHANNELS: [(&str, &str, &str, &str); 12] = [
        ("retail", "Standard", "Mainline", "12.1.7.71319"),
        ("forever", "Camelot", "Camelot", "1.60.1.71037"),
        ("classic", "Mists", "Mists", "5.5.4.71089"),
        ("titan", "Wrath", "Wrath", "3.80.2.70522"),
        ("anniversary", "TBC", "TBC", "2.5.6.70577"),
        ("classic-era", "Vanilla", "Vanilla", "1.15.9.70576"),
        ("ptr", "Standard", "Mainline", "12.1.8.91"),
        ("ptr2", "Standard", "Mainline", "12.1.8.92"),
        ("beta", "Standard", "Mainline", "12.1.8.93"),
        ("classic-ptr", "Mists", "Mists", "5.5.4.94"),
        ("forever-ptr", "Camelot", "Camelot", "1.60.2.71347"),
        ("classic-era-ptr", "Vanilla", "Vanilla", "1.15.9.96"),
    ];

    fn archive(dir: &Path, channel: &str, suffix: &str, version: &str) -> Value {
        let spec = resolve_channel(channel).unwrap();
        let iface = parse_build(version).unwrap().interface;
        let folder = "Interface/AddOns/Blizzard_FrameXML";
        let files = vec![
            ("version.txt".into(), version.as_bytes().to_vec()),
            (
                format!("{folder}/Blizzard_FrameXML_{suffix}.toc"),
                format!("## Interface: {iface}").into_bytes(),
            ),
            (format!("{folder}/A.lua"), b"upper = 1".to_vec()),
            (format!("{folder}/a.lua"), b"lower = 1".to_vec()),
        ];
        Snapshot::build(channel, files)
            .unwrap()
            .publish(&dir.join(format!("{channel}.lycsrc")))
            .unwrap();
        json!({"commit":channel, "file":format!("{channel}.lycsrc"), "source_ref":format!("refs/heads/{}",spec.source_ref)})
    }

    #[test]
    fn twelve_exact_channel_bindings_and_six_independent_test_gaps() {
        let temp = tempdir().unwrap();
        let dir = temp.path().join("snapshots");
        fs::create_dir(&dir).unwrap();
        let mut bindings = json!({});
        for (channel, _, suffix, version) in CHANNELS {
            bindings[format!("channel:{channel}")] = archive(&dir, channel, suffix, version);
        }
        let write = |snapshots: &Value| {
            fs::write(
                temp.path().join("gc-roots.json"),
                json!({"version":1,"snapshots":snapshots}).to_string(),
            )
            .unwrap()
        };
        write(&bindings);
        for (channel, game, suffix, version) in CHANNELS {
            let spec = resolve_channel(channel).unwrap();
            let source = SnapshotSourceLayer::open(temp.path(), &spec).unwrap();
            assert_eq!(source.snapshot_commit(), Some(channel));
            let profile = source.profile(&spec, "enUS", Some(version));
            assert_eq!(
                format!("{}.{}", profile.build_version, profile.build_number),
                version
            );
            assert_eq!(profile.source_family.load_context_family_game().1, game);
            assert_eq!(profile.alignment, AlignmentLevel::Verified);
            assert_eq!(profile.product.is_some(), spec.product.is_some());
            let tocs = source.list_addon_tocs(SourceOrigin::Blizzard, "blizzard_framexml");
            assert_eq!(
                tocs,
                [format!(
                    "Interface/AddOns/Blizzard_FrameXML/Blizzard_FrameXML_{suffix}.toc"
                )]
            );
            assert!(
                profile
                    .source_family
                    .toc_suffixes()
                    .contains(&format!("_{suffix}").as_str())
            );
            if spec.product.is_none() {
                bindings
                    .as_object_mut()
                    .unwrap()
                    .remove(&format!("channel:{channel}"));
            }
        }
        write(&bindings);
        for spec in ChannelCatalog::ALL.channels {
            assert_eq!(
                SnapshotSourceLayer::open(temp.path(), spec)
                    .unwrap()
                    .snapshot_commit()
                    .is_some(),
                spec.product.is_some()
            );
        }
    }

    #[test]
    fn rejects_misbound_corrupt_and_escaping_archives_and_reports_case_collisions() {
        let temp = tempdir().unwrap();
        let dir = temp.path().join("snapshots");
        fs::create_dir(&dir).unwrap();
        let spec = resolve_channel("retail").unwrap();
        let binding = archive(&dir, "retail", "Mainline", "12.1.7.1");
        let write = |b: &Value| {
            fs::write(
                temp.path().join("gc-roots.json"),
                json!({"version":1,"snapshots":{"channel:retail":b}}).to_string(),
            )
            .unwrap()
        };
        write(&binding);
        {
            let layer = SnapshotSourceLayer::open(temp.path(), &spec).unwrap();
            let origin = SourceOrigin::Blizzard;
            assert_eq!(
                &*layer
                    .read_file_checked(origin, "Interface/AddOns/Blizzard_FrameXML/A.lua")
                    .unwrap(),
                b"upper = 1"
            );
            assert!(
                matches!(layer.read_file_checked(origin, "interface/addons/blizzard_framexml/A.LUA"), Err(SourceReadError::Ambiguous(paths)) if paths.len()==2)
            );
            assert!(matches!(
                layer.read_file_checked(origin, "../version.txt"),
                Err(SourceReadError::OutOfBounds(_))
            ));
        }
        for (field, value) in [
            ("commit", "other"),
            ("file", "../retail.lycsrc"),
            ("source_ref", "refs/heads/ptr"),
        ] {
            let mut bad = binding.clone();
            bad[field] = value.into();
            write(&bad);
            assert!(SnapshotSourceLayer::open(temp.path(), &spec).is_err());
        }
        write(&binding);
        fs::write(dir.join("retail.lycsrc"), b"corrupt").unwrap();
        assert!(SnapshotSourceLayer::open(temp.path(), &spec).is_err());
    }

    #[test]
    fn mounts_by_logical_name_and_confines_reads_to_authorized_owner() {
        let temp = tempdir().unwrap();
        let mut layer = SnapshotSourceLayer::default();
        let spec = resolve_channel("retail").unwrap();
        for (folder, file, logical) in [
            ("addon", "Lychee Dev.toc", "Lychee Dev"),
            ("RurutiaSuite", "rurutiasuite_Mainline.toc", "RurutiaSuite"),
        ] {
            let root = temp.path().join(folder);
            fs::create_dir(&root).unwrap();
            fs::write(root.join(file), "## Interface: 120107\nMiXeD.lua").unwrap();
            fs::write(root.join("MiXeD.lua"), logical).unwrap();
            layer.mount(&root, None, &spec, 120107).unwrap();
            let rel = format!("Interface\\AddOns\\{logical}\\mixed.LUA");
            assert_eq!(
                &*layer.read_file_checked(SourceOrigin::Addon, &rel).unwrap(),
                logical.as_bytes()
            );
            assert_eq!(
                layer.read_file_checked(SourceOrigin::Blizzard, &rel),
                Err(SourceReadError::NotFound)
            );
            assert!(matches!(
                layer.read_file_checked(SourceOrigin::Addon, &format!("{logical}/../other")),
                Err(SourceReadError::OutOfBounds(_))
            ));
        }
        assert_eq!(
            layer.list_addon_dirs(SourceOrigin::Addon),
            ["Lychee Dev", "RurutiaSuite"]
        );
        assert!(
            layer
                .mount(
                    &temp.path().join("addon"),
                    Some(&temp.path().join("RurutiaSuite/rurutiasuite_Mainline.toc")),
                    &spec,
                    120107
                )
                .is_err()
        );
        let root = temp.path().join("Blizzard_FrameXML");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("Blizzard_FrameXML.toc"), "").unwrap();
        assert!(layer.mount(&root, None, &spec, 120107).is_err());
        let root = temp.path().join("addon");
        fs::write(root.join("Another.toc"), "").unwrap();
        assert!(resolve_logical_addon_name(&root, &root.join("Lychee Dev.toc")).is_err());
    }

    #[test]
    fn local_snapshots_expose_real_blizzard_sources_when_bound() {
        let cache = crate::cache::cache_root().unwrap();
        for spec in ChannelCatalog::ALL.channels {
            let layer = SnapshotSourceLayer::open(&cache, spec).unwrap();
            let Some(commit) = layer.snapshot_commit() else {
                continue;
            };
            let dirs = layer.list_addon_dirs(SourceOrigin::Blizzard);
            let tocs = layer.list_addon_tocs(SourceOrigin::Blizzard, "Blizzard_FrameXML");
            assert!(!tocs.is_empty(), "{commit}");
            assert!(
                !layer
                    .read_file_checked(SourceOrigin::Blizzard, &tocs[0])
                    .unwrap()
                    .is_empty()
            );
            let profile = layer.profile(spec, "zhCN", None);
            eprintln!(
                "{} {commit}: {}.{} interface {} ({} addon directories)",
                spec.id.as_str(),
                profile.build_version,
                profile.build_number,
                profile.interface_version,
                dirs.len()
            );
        }
    }
}
