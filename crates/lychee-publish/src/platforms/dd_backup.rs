//! Local DD configuration backup scanning, packing and upload verification.
use super::{archive, game_type, input, number};
use crate::PublishError;
pub use crate::platform::BackupComponentDigest as DdPackedComponent;
use lychee_core::{ProductCatalog, ProductId, reject_symlink_or_reparse};
use md5::{Digest, Md5};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const COMPONENT_BYTE_LIMIT: u64 = 300 * 1024 * 1024;
const MANIFEST_BYTE_LIMIT: u64 = 1024 * 1024;
// The outer ZIP also contains the manifest and the headers for at most six members.
pub(crate) const ARCHIVE_BYTE_LIMIT: u64 = COMPONENT_BYTE_LIMIT + MANIFEST_BYTE_LIMIT + 64 * 1024;
const BACKUP_GROUPS: [&str; 5] = ["known_addon", "unknown_addon", "wtf", "material", "font"];
pub(super) struct BackupBundle {
    pub(super) manifest: Value,
    pub(super) groups: Vec<(&'static str, Vec<u8>)>,
    pub(super) components: BTreeMap<String, DdPackedComponent>,
}

pub(super) fn backup_bundle(bytes: &[u8]) -> Result<BackupBundle, PublishError> {
    archive::check_bytes(bytes)?;
    let invalid = || input("invalid DD backup manifest or component archive");
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| invalid())?;
    let manifest = {
        let mut raw = Vec::new();
        zip.by_name("manifest.json")
            .map_err(|_| invalid())?
            .take(MANIFEST_BYTE_LIMIT + 1)
            .read_to_end(&mut raw)
            .map_err(|_| invalid())?;
        if raw.len() as u64 > MANIFEST_BYTE_LIMIT {
            return Err(invalid());
        }
        serde_json::from_slice::<Value>(&raw).map_err(|_| invalid())?
    };
    if manifest["name"]
        .as_str()
        .is_some_and(|name| name.chars().count() > 14)
    {
        return Err(input("DD backup name exceeds 14 characters"));
    }
    if game_type(&manifest).is_none() || backup_projection(&manifest).is_none() {
        return Err(invalid());
    }
    let mut groups = Vec::new();
    let mut components = BTreeMap::new();
    let mut remaining = COMPONENT_BYTE_LIMIT;
    for group in BACKUP_GROUPS {
        let spec = manifest
            .get(group)
            .filter(|item| item.is_object())
            .ok_or_else(invalid)?;
        let size = number(&spec["size"]).ok_or_else(invalid)?;
        if size == 0 {
            components.insert(
                group.into(),
                DdPackedComponent {
                    size,
                    md5: String::new(),
                },
            );
            continue;
        }
        if size > remaining {
            return Err(invalid());
        }
        remaining -= size;
        let mut bytes = Vec::new();
        zip.by_name(&format!("{group}.zip"))
            .map_err(|_| invalid())?
            .take(size + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| invalid())?;
        let md5 = hex::encode(Md5::digest(&bytes));
        if bytes.len() as u64 != size
            || spec["md5"]
                .as_str()
                .is_none_or(|hash| !hash.eq_ignore_ascii_case(&md5))
        {
            return Err(invalid());
        }
        archive::check_bytes(&bytes)?;
        components.insert(group.into(), DdPackedComponent { size, md5 });
        groups.push((group, bytes));
    }
    if groups.is_empty() || zip.len() != groups.len() + 1 {
        return Err(invalid());
    }
    Ok(BackupBundle {
        manifest,
        groups,
        components,
    })
}

pub(super) fn backup_components_match(
    value: &Value,
    components: Option<&BTreeMap<String, DdPackedComponent>>,
) -> bool {
    BACKUP_GROUPS.into_iter().all(|group| {
        let reported = &value[group];
        let expected = components.and_then(|components| components.get(group));
        reported
            .get("size")
            .is_none_or(|size| expected.is_some_and(|expected| number(size) == Some(expected.size)))
            && reported.get("md5").is_none_or(|md5| {
                expected.is_some_and(|expected| {
                    md5.as_str()
                        .is_some_and(|md5| md5.eq_ignore_ascii_case(&expected.md5))
                })
            })
    })
}

pub(super) fn backup_projection(value: &Value) -> Option<Value> {
    let mut groups = serde_json::Map::new();
    for group in BACKUP_GROUPS {
        let key = if group == "wtf" { "accounts" } else { "items" };
        let entries = match value.get(group) {
            None | Some(Value::Null) => Vec::new(),
            Some(group_obj) => match group_obj.get(key) {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(items)) => items.clone(),
                _ => return None,
            },
        };
        groups.insert(group.into(), Value::Array(entries));
    }
    let name = match value.get("name") {
        None | Some(Value::Null) => "",
        Some(Value::String(name)) => name.as_str(),
        _ => return None,
    };
    Some(json!({"groups": groups, "name": name}))
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct DdBackupScanReport {
    pub root: PathBuf,
    pub addons: Vec<String>,
    pub materials: Vec<String>,
    pub fonts: Vec<String>,
    pub wtf_accounts: Vec<DdScannedWtfAccount>,
    pub has_wtf_root_files: bool,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct DdScannedWtfAccount {
    pub account: String,
    pub has_common: bool,
    pub roles: Vec<DdScannedWtfRole>,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct DdScannedWtfRole {
    pub server: String,
    pub name: String,
    pub selector: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DdWtfRoleSpec {
    pub server: String,
    pub name: String,
}
fn enabled() -> bool {
    true
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DdWtfAccountSpec {
    pub account: String,
    #[serde(default = "enabled")]
    pub include_common: bool,
    #[serde(default)]
    pub all_roles: bool,
    #[serde(default)]
    pub roles: Vec<DdWtfRoleSpec>,
}
#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DdBackupPackSpec {
    pub root: PathBuf,
    #[schemars(range(min = 1))]
    pub game_type: u64,
    #[schemars(length(min = 1, max = 14))]
    pub name: Option<String>,
    pub output: PathBuf,
    #[serde(default)]
    pub all: bool,
    #[serde(default)]
    pub known_addons: Vec<String>,
    #[serde(default)]
    pub unknown_addons: Vec<String>,
    #[serde(default)]
    pub materials: Vec<String>,
    #[serde(default)]
    pub fonts: Vec<String>,
    #[serde(default)]
    pub wtf_accounts: Vec<DdWtfAccountSpec>,
    #[serde(default)]
    pub include_wtf_root: bool,
}

#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct DdBackupGroupManifest<T> {
    pub items: Vec<T>,
    pub size: u64,
    pub md5: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir_md5: Option<BTreeMap<String, String>>,
}
#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct DdBackupKnownAddonItem {
    pub name: String,
    pub dirs: Vec<String>,
    pub modified: bool,
    pub dir_md5: BTreeMap<String, String>,
}
#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct DdBackupMaterialItem {
    pub name: String,
    pub desc: String,
}
#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct DdBackupWtfManifest {
    pub accounts: Vec<DdBackupWtfAccount>,
    pub size: u64,
    pub md5: String,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct DdBackupWtfAccount {
    pub name: String,
    pub servers: Vec<DdBackupWtfServer>,
    pub wa_list: Vec<Value>,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct DdBackupWtfServer {
    pub name: String,
    pub items: Vec<String>,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct DdBackupManifest {
    #[schemars(range(min = 1))]
    pub game_type: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 14))]
    pub name: Option<String>,
    pub known_addon: DdBackupGroupManifest<DdBackupKnownAddonItem>,
    pub unknown_addon: DdBackupGroupManifest<String>,
    pub material: DdBackupGroupManifest<DdBackupMaterialItem>,
    pub font: DdBackupGroupManifest<String>,
    pub wtf: DdBackupWtfManifest,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct DdBackupPackReport {
    pub output: PathBuf,
    pub game_type: u64,
    pub name: Option<String>,
    pub archive_bytes: u64,
    pub archive_blake3: String,
    pub components: BTreeMap<String, DdPackedComponent>,
    pub manifest: DdBackupManifest,
}

pub const fn game_type_for_product(product: ProductId) -> u64 {
    match product {
        ProductId::Retail => 10001,
        ProductId::Titan => 2,
        ProductId::ClassicEra => 3,
        ProductId::Anniversary => 4,
        ProductId::Classic => 6,
        ProductId::Forever => 7,
    }
}

fn fs_error(path: &Path, err: impl std::fmt::Display) -> PublishError {
    input(&format!("DD backup {}: {err}", path.display()))
}

/// Lists one level without following links. Absent optional game directories are empty.
fn entries(dir: &Path) -> Result<Vec<(String, bool)>, PublishError> {
    match reject_symlink_or_reparse(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(fs_error(dir, e)),
        Ok(_) => {}
    }
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for entry in fs::read_dir(dir).map_err(|e| fs_error(dir, e))? {
        let entry = entry.map_err(|e| fs_error(dir, e))?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| input("non-UTF-8 backup path"))?;
        if !archive::safe_member(&name) || !seen.insert(name.to_lowercase()) {
            return Err(fs_error(&entry.path(), "unsafe or duplicate member name"));
        }
        let info =
            reject_symlink_or_reparse(&entry.path()).map_err(|e| fs_error(&entry.path(), e))?;
        if !info.is_dir() && !info.is_file() {
            return Err(fs_error(
                &entry.path(),
                "expected regular file or directory",
            ));
        }
        rows.push((name, info.is_dir()));
    }
    rows.sort_unstable();
    Ok(rows)
}

pub fn scan_dd_backup_root(root: &Path) -> Result<DdBackupScanReport, PublishError> {
    let absolute = std::path::absolute(root).map_err(|e| fs_error(root, e))?;
    for ancestor in absolute.ancestors() {
        let info = reject_symlink_or_reparse(ancestor).map_err(|e| fs_error(ancestor, e))?;
        if !info.is_dir() {
            return Err(fs_error(ancestor, "expected directory"));
        }
    }
    let interface = root.join("Interface");
    let mut addons = vec![];
    let mut materials = vec![];
    for (name, dir) in entries(&interface)? {
        if name.eq_ignore_ascii_case("AddOns") {
            let base = interface.join(name);
            for (addon, is_dir) in entries(&base)? {
                if is_dir {
                    walk_files(&base.join(&addon), &mut |_| {})?;
                    addons.push(addon);
                }
            }
        } else {
            if dir {
                walk_files(&interface.join(&name), &mut |_| {})?;
            }
            materials.push(name);
        }
    }
    let fonts = entries(&root.join("Fonts"))?
        .into_iter()
        .filter(|(name, dir)| {
            !dir && Path::new(name)
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("ttf") || s.eq_ignore_ascii_case("otf"))
        })
        .map(|(n, _)| n)
        .collect();
    let wtf = root.join("WTF");
    let has_wtf_root_files = entries(&wtf)?.iter().any(|(_, dir)| !dir);
    let mut wtf_accounts = vec![];
    for (account, dir) in entries(&wtf.join("Account"))? {
        if !dir || account.eq_ignore_ascii_case("SavedVariables") {
            continue;
        }
        let base = wtf.join("Account").join(&account);
        let mut roles = vec![];
        let mut has_common = false;
        for (server, dir) in entries(&base)? {
            if !dir || server.eq_ignore_ascii_case("SavedVariables") {
                if dir {
                    walk_files(&base.join(server), &mut |_| {})?;
                }
                has_common = true;
                continue;
            }
            for (name, dir) in entries(&base.join(&server))? {
                if dir {
                    walk_files(&base.join(&server).join(&name), &mut |_| {})?;
                }
                if dir && !name.eq_ignore_ascii_case("SavedVariables") {
                    roles.push(DdScannedWtfRole {
                        selector: format!("{account}/{server}/{name}"),
                        server: server.clone(),
                        name,
                    });
                }
            }
        }
        wtf_accounts.push(DdScannedWtfAccount {
            account,
            has_common,
            roles,
        });
    }
    Ok(DdBackupScanReport {
        root: absolute,
        addons,
        materials,
        fonts,
        wtf_accounts,
        has_wtf_root_files,
    })
}

// Resolve all user-supplied names against directory entries before constructing paths.
fn selection<'a>(
    available: impl IntoIterator<Item = &'a str>,
    requested: &[String],
    all: bool,
) -> Result<Vec<String>, PublishError> {
    let names: BTreeMap<_, _> = available
        .into_iter()
        .map(|n| (n.to_lowercase(), n))
        .collect();
    let mut selected = BTreeSet::new();
    for name in requested {
        let found = names
            .get(&name.to_lowercase())
            .ok_or_else(|| input(&format!("absent DD backup selection: {name}")))?;
        if !selected.insert(*found) {
            return Err(input(&format!("duplicate DD backup selection: {name}")));
        }
    }
    if all {
        selected.extend(names.values().copied());
    }
    Ok(selected.into_iter().map(str::to_owned).collect())
}

type Sources = BTreeMap<String, Vec<PathBuf>>;

fn common_files(dir: &Path) -> Result<Vec<PathBuf>, PublishError> {
    Ok(entries(dir)?
        .into_iter()
        .filter(|(name, dir)| !dir || name.eq_ignore_ascii_case("SavedVariables"))
        .map(|(name, _)| dir.join(name))
        .collect())
}

fn wtf_sources(
    spec: &DdBackupPackSpec,
    scan: &DdBackupScanReport,
) -> Result<(Sources, Vec<DdBackupWtfAccount>), PublishError> {
    let base = scan.root.join("WTF");
    let mut sources = Sources::new();
    if spec.include_wtf_root || spec.all {
        sources.insert(
            String::new(),
            entries(&base)?
                .into_iter()
                .filter(|(_, dir)| !dir)
                .map(|(n, _)| base.join(n))
                .collect(),
        );
    }
    let names: Vec<_> = spec
        .wtf_accounts
        .iter()
        .map(|a| a.account.clone())
        .collect();
    let accounts = selection(
        scan.wtf_accounts.iter().map(|a| a.account.as_str()),
        &names,
        spec.all,
    )?;
    let mut metadata = vec![];
    for account in accounts {
        let scanned = scan
            .wtf_accounts
            .iter()
            .find(|a| a.account == account)
            .ok_or_else(|| input("missing scanned account"))?;
        let chosen = spec
            .wtf_accounts
            .iter()
            .find(|a| a.account.to_lowercase() == account.to_lowercase());
        let common = spec.all || chosen.is_none_or(|a| a.include_common);
        let root = base.join("Account").join(&account);
        let mut paths = if common { common_files(&root)? } else { vec![] };
        let requested = chosen
            .into_iter()
            .flat_map(|a| &a.roles)
            .map(|r| format!("{}/{}/{}", account, r.server, r.name))
            .collect::<Vec<_>>();
        let selected = selection(
            scanned.roles.iter().map(|r| r.selector.as_str()),
            &requested,
            spec.all || chosen.is_some_and(|a| a.all_roles),
        )?;
        let selected: BTreeSet<_> = selected.into_iter().collect();
        let mut servers: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for role in scanned
            .roles
            .iter()
            .filter(|r| selected.contains(&r.selector))
        {
            let server = root.join(&role.server);
            if common && !servers.contains_key(&role.server) {
                paths.extend(common_files(&server)?);
            }
            paths.push(server.join(&role.name));
            servers
                .entry(role.server.clone())
                .or_default()
                .push(role.name.clone());
        }
        if !paths.is_empty() {
            sources.insert(account.clone(), paths);
            metadata.push(DdBackupWtfAccount {
                name: account,
                servers: servers
                    .into_iter()
                    .map(|(name, items)| DdBackupWtfServer { name, items })
                    .collect(),
                wa_list: vec![],
            });
        }
    }
    Ok((sources, metadata))
}
fn walk_files(path: &Path, visit: &mut impl FnMut(&Path)) -> Result<(), PublishError> {
    let info = reject_symlink_or_reparse(path).map_err(|e| fs_error(path, e))?;
    if info.is_file() {
        visit(path);
    } else if info.is_dir() {
        for (name, dir) in entries(path)? {
            let child = path.join(name);
            if dir {
                walk_files(&child, visit)?;
            } else {
                visit(&child);
            }
        }
    } else {
        return Err(fs_error(path, "expected regular file or directory"));
    }
    Ok(())
}

fn zip_error(e: impl std::fmt::Display) -> PublishError {
    input(&format!("DD backup ZIP: {e}"))
}

// Bound the compressed output during writes, including the ZIP central directory.
struct ComponentWriter {
    data: Cursor<Vec<u8>>,
    limit: u64,
}
impl Write for ComponentWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() as u64 > self.limit.saturating_sub(self.data.position()) {
            return Err(io::Error::other("DD backup components exceed 300 MiB"));
        }
        self.data.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Seek for ComponentWriter {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.data.seek(pos)
    }
}

fn pack_component(
    base: &Path,
    sources: Sources,
    remaining: u64,
) -> Result<(Vec<u8>, BTreeMap<String, String>), PublishError> {
    let mut zip = None;
    let options =
        zip::write::SimpleFileOptions::default().last_modified_time(zip::DateTime::default());
    let mut seen = BTreeSet::new();
    let mut dir_md5 = BTreeMap::new();
    let mut buffer = [0_u8; 64 * 1024];
    for (item, sources) in sources {
        let mut paths = Vec::new();
        for source in sources {
            walk_files(&source, &mut |path| paths.push(path.to_owned()))?;
        }
        let mut directory = Md5::new();
        if paths.is_empty() {
            continue;
        }
        let mut members = Vec::with_capacity(paths.len());
        for path in paths {
            let rel = path
                .strip_prefix(base)
                .ok()
                .and_then(Path::to_str)
                .ok_or_else(|| fs_error(&path, "invalid archive base"))?;
            members.push((rel.replace(std::path::MAIN_SEPARATOR, "/"), path));
        }
        members.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for (member, path) in members {
            if !archive::safe_member(&member) || !seen.insert(member.to_lowercase()) {
                return Err(fs_error(&path, "unsafe or duplicate ZIP member"));
            }
            let zip = zip.get_or_insert_with(|| {
                zip::ZipWriter::new(ComponentWriter {
                    data: Cursor::new(Vec::new()),
                    limit: remaining,
                })
            });
            zip.start_file(&member, options).map_err(zip_error)?;
            let mut file = fs::File::open(&path).map_err(|e| fs_error(&path, e))?;
            let mut digest = Md5::new();
            loop {
                let n = file.read(&mut buffer).map_err(|e| fs_error(&path, e))?;
                if n == 0 {
                    break;
                }
                digest.update(&buffer[..n]);
                zip.write_all(&buffer[..n]).map_err(zip_error)?;
            }
            directory.update(member.as_bytes());
            directory.update([0]);
            directory.update(digest.finalize());
        }
        dir_md5.insert(item, hex::encode(directory.finalize()));
    }
    let Some(zip) = zip else {
        return Ok((Vec::new(), dir_md5));
    };
    let bytes = zip.finish().map_err(zip_error)?.data.into_inner();
    Ok((bytes, dir_md5))
}

pub fn pack_dd_backup(
    spec: &DdBackupPackSpec,
    protected_roots: &[PathBuf],
) -> Result<DdBackupPackReport, PublishError> {
    if spec.game_type == 0
        || spec
            .name
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || s.chars().count() > 14)
    {
        return Err(input(
            "DD backup requires a positive game_type and a non-blank name of at most 14 characters when supplied",
        ));
    }
    let scan = scan_dd_backup_root(&spec.root)?;
    let root = scan
        .root
        .canonicalize()
        .map_err(|e| fs_error(&scan.root, e))?;
    let mut roots = protected_roots.to_vec();
    roots.push(root.clone());
    if let Some(parent) = root.parent()
        && let Some(folder) = root.file_name().and_then(|s| s.to_str())
        && ProductCatalog::ALL
            .products
            .iter()
            .any(|p| p.folder.eq_ignore_ascii_case(folder))
    {
        roots.push(parent.to_owned());
    }
    let output = crate::validate_backup_output(&spec.output, &roots)?;
    let known = selection(
        scan.addons.iter().map(String::as_str),
        &spec.known_addons,
        false,
    )?;
    let unknown = selection(
        scan.addons
            .iter()
            .filter(|n| !known.contains(n))
            .map(String::as_str),
        &spec.unknown_addons,
        spec.all,
    )?;
    let materials = selection(
        scan.materials.iter().map(String::as_str),
        &spec.materials,
        spec.all,
    )?;
    let fonts = selection(scan.fonts.iter().map(String::as_str), &spec.fonts, spec.all)?;
    let interface = scan.root.join("Interface");
    let addons = entries(&interface)?
        .into_iter()
        .find(|(s, _)| s.eq_ignore_ascii_case("AddOns"))
        .map_or_else(|| interface.join("AddOns"), |(s, _)| interface.join(s));
    let sources = |base: &Path, names: Vec<String>| -> Sources {
        names
            .into_iter()
            .map(|n| {
                let path = base.join(&n);
                (n, vec![path])
            })
            .collect()
    };
    let (wtf, mut accounts) = wtf_sources(spec, &scan)?;
    let mut manifest = DdBackupManifest {
        game_type: spec.game_type,
        name: spec.name.clone(),
        known_addon: Default::default(),
        unknown_addon: Default::default(),
        material: Default::default(),
        font: Default::default(),
        wtf: Default::default(),
    };
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored = zip::write::SimpleFileOptions::default()
        .last_modified_time(zip::DateTime::default())
        .compression_method(zip::CompressionMethod::Stored);
    let mut remaining = COMPONENT_BYTE_LIMIT;
    for (group, base, paths) in [
        ("known_addon", &addons, sources(&addons, known)),
        ("unknown_addon", &addons, sources(&addons, unknown)),
        ("material", &interface, sources(&interface, materials)),
        ("font", &scan.root, sources(&scan.root.join("Fonts"), fonts)),
        ("wtf", &scan.root, wtf),
    ] {
        let (bytes, hashes) = pack_component(base, paths, remaining)?;
        let size = bytes.len() as u64;
        remaining -= size;
        let md5 = if bytes.is_empty() {
            String::new()
        } else {
            zip.start_file(format!("{group}.zip"), stored)
                .map_err(zip_error)?;
            zip.write_all(&bytes).map_err(zip_error)?;
            hex::encode(Md5::digest(&bytes))
        };
        match group {
            "known_addon" => {
                let items = hashes
                    .into_iter()
                    .map(|(name, hash)| DdBackupKnownAddonItem {
                        dirs: vec![name.clone()],
                        modified: true,
                        dir_md5: BTreeMap::from([(name.clone(), hash)]),
                        name,
                    })
                    .collect();
                manifest.known_addon = DdBackupGroupManifest {
                    items,
                    size,
                    md5,
                    dir_md5: None,
                };
            }
            "material" => {
                let items = hashes
                    .keys()
                    .map(|name| DdBackupMaterialItem {
                        name: name.clone(),
                        desc: String::new(),
                    })
                    .collect();
                manifest.material = DdBackupGroupManifest {
                    items,
                    size,
                    md5,
                    dir_md5: Some(hashes),
                };
            }
            "wtf" => {
                accounts.retain(|a| hashes.contains_key(&a.name));
                manifest.wtf = DdBackupWtfManifest {
                    accounts: std::mem::take(&mut accounts),
                    size,
                    md5,
                };
            }
            _ => {
                let details = DdBackupGroupManifest {
                    items: hashes.keys().cloned().collect(),
                    size,
                    md5,
                    dir_md5: Some(hashes),
                };
                if group == "font" {
                    manifest.font = details;
                } else {
                    manifest.unknown_addon = details;
                }
            }
        }
    }
    zip.start_file("manifest.json", stored).map_err(zip_error)?;
    serde_json::to_writer(&mut zip, &manifest).map_err(zip_error)?;
    let bytes = zip.finish().map_err(zip_error)?.into_inner();
    let components = backup_bundle(&bytes)?.components;
    // Packing can take minutes. Resolve the destination again immediately before writing.
    let output = crate::validate_backup_output(&output, &roots)?;
    let parent = output
        .parent()
        .ok_or_else(|| input("DD backup output requires parent directory"))?;
    fs::create_dir_all(parent).map_err(|e| fs_error(parent, e))?;
    lychee_core::replace_output(&output, |writer| writer.write_all(&bytes))
        .map_err(|e| fs_error(&output, e))?;
    Ok(DdBackupPackReport {
        output,
        game_type: spec.game_type,
        name: spec.name.clone(),
        archive_bytes: bytes.len() as u64,
        archive_blake3: blake3::hash(&bytes).to_string(),
        components,
        manifest,
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, DdBackupPackSpec) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("WoW/_forever_");
        for path in [
            "Interface/AddOns/Raid/Raid.toc",
            "Interface/AddOns/Solo/main.lua",
            "Interface/Icons/a.tga",
            "Interface/readme",
            "Fonts/A.TTF",
            "Fonts/ignore.txt",
            "Fonts/extra.otf",
            "WTF/Config.wtf",
            "WTF/Account/SavedVariables/global.lua",
            "WTF/Account/User/account.txt",
            "WTF/Account/User/SavedVariables/a.lua",
            "WTF/Account/User/Realm/realm.txt",
            "WTF/Account/User/Realm/Chosen/c.lua",
            "WTF/Account/User/Realm/Other/o.lua",
        ] {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"fixture").unwrap();
        }
        let spec = DdBackupPackSpec {
            root,
            output: dir.path().join("out/backup.zip"),
            game_type: 7,
            all: true,
            known_addons: vec!["Raid".into()],
            name: Some("无限服".into()),
            ..Default::default()
        };
        (dir, spec)
    }

    fn members(bytes: &[u8]) -> Vec<String> {
        let zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut names = zip.file_names().map(str::to_owned).collect::<Vec<_>>();
        names.sort();
        names
    }
    #[test]
    fn game_types_match_dd_catalog_for_all_products() {
        let mappings: BTreeMap<_, _> = ProductCatalog::ALL
            .products
            .iter()
            .map(|p| (p.folder, game_type_for_product(p.id)))
            .collect();
        assert_eq!(
            mappings,
            BTreeMap::from([
                ("_retail_", 10001),
                ("_classic_titan_", 2),
                ("_classic_era_", 3),
                ("_anniversary_", 4),
                ("_classic_", 6),
                ("_forever_", 7)
            ])
        );
    }

    #[test]
    fn scan_and_pack_all_components_are_deterministic_and_uploadable() {
        let (_dir, spec) = setup();
        let scan = scan_dd_backup_root(&spec.root).unwrap();
        assert_eq!(scan.addons, ["Raid", "Solo"]);
        assert_eq!(scan.materials, ["Icons", "readme"]);
        assert_eq!(scan.fonts, ["A.TTF", "extra.otf"]);
        assert!(scan.has_wtf_root_files && scan.wtf_accounts[0].has_common);
        assert_eq!(scan.wtf_accounts[0].roles[0].selector, "User/Realm/Chosen");
        let report = pack_dd_backup(&spec, &[]).unwrap();
        let bytes = fs::read(&spec.output).unwrap();
        assert_eq!(report.archive_bytes, bytes.len() as u64);
        assert_eq!(report.archive_blake3, blake3::hash(&bytes).to_string());
        let bundle = backup_bundle(&bytes).unwrap();
        assert_eq!(bundle.manifest, json!(report.manifest));
        for (group, b) in bundle.groups {
            assert_eq!(report.components[group].md5, hex::encode(Md5::digest(&b)));
            assert_eq!(report.components[group].size, b.len() as u64);
            let names = members(&b);
            match group {
                "known_addon" => assert_eq!(names, ["Raid/Raid.toc"]),
                "unknown_addon" => assert_eq!(names, ["Solo/main.lua"]),
                "font" => assert_eq!(names, ["Fonts/A.TTF", "Fonts/extra.otf"]),
                "material" => assert_eq!(names, ["Icons/a.tga", "readme"]),
                "wtf" => assert_eq!(
                    names,
                    [
                        "WTF/Account/User/Realm/Chosen/c.lua",
                        "WTF/Account/User/Realm/Other/o.lua",
                        "WTF/Account/User/Realm/realm.txt",
                        "WTF/Account/User/SavedVariables/a.lua",
                        "WTF/Account/User/account.txt",
                        "WTF/Config.wtf"
                    ]
                ),
                _ => unreachable!(),
            }
        }
        assert_eq!(
            pack_dd_backup(&spec, &[]).unwrap().archive_blake3,
            report.archive_blake3
        );
        fs::write(spec.root.join("Interface/Icons/a.tga"), b"other").unwrap();
        let changed = pack_dd_backup(&spec, &[]).unwrap();
        assert_ne!(
            changed.manifest.material.dir_md5,
            report.manifest.material.dir_md5
        );
        assert_eq!(changed.manifest.font.dir_md5, report.manifest.font.dir_md5);
    }
    #[test]
    fn selective_wtf_excludes_common_other_roles_and_root_files() {
        let (_dir, mut spec) = setup();
        spec.all = false;
        spec.known_addons.clear();
        spec.wtf_accounts=serde_json::from_value(json!([{"account":"User","include_common":false,"roles":[{"server":"Realm","name":"Chosen"}]}])).unwrap();
        let result = pack_dd_backup(&spec, &[]).unwrap();
        assert_eq!(result.manifest.wtf.accounts[0].servers[0].items, ["Chosen"]);
        let b = backup_bundle(&fs::read(&spec.output).unwrap()).unwrap();
        assert_eq!(b.groups.len(), 1);
        assert_eq!(
            members(&b.groups[0].1),
            ["WTF/Account/User/Realm/Chosen/c.lua"]
        );
    }

    #[test]
    fn rejected_specs_preserve_existing_output_and_protect_game_roots() {
        let (dir, spec) = setup();
        fs::create_dir_all(spec.output.parent().unwrap()).unwrap();
        fs::write(&spec.output, b"original").unwrap();
        for patch in [
            json!({"known_addons":["Raid","RAID"]}),
            json!({"unknown_addons":["rAid"]}),
            json!({"materials":["Not present"]}),
            json!({"wtf_accounts":[{"account":"User","roles":[{"server":"Realm","name":"Missing"}]}]}),
            json!({"wtf_accounts":[{"account":"User"},{"account":"user"}]}),
            json!({"all":false,"known_addons":[]}),
            json!({"name":" "}),
            json!({"name":"荔".repeat(15)}),
            json!({"game_type":0}),
            json!({"output":spec.root.join("inside.zip")}),
            json!({"output":spec.root.parent().unwrap().join("other/inside.zip")}),
            json!({"output":dir.path().join("protected/new.zip")}),
        ] {
            let mut value = json!(spec);
            value
                .as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            let bad = serde_json::from_value(value).unwrap();
            assert!(
                pack_dd_backup(&bad, &[dir.path().join("protected")]).is_err(),
                "{patch}"
            );
            assert_eq!(fs::read(&spec.output).unwrap(), b"original");
        }
        assert!(!spec.root.join("inside.zip").exists());
        assert!(!dir.path().join("protected").exists());
        assert!(scan_dd_backup_root(&spec.output).is_err());
        assert!(scan_dd_backup_root(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn rejects_linked_source_and_linked_destination_inside_game() {
        let (dir, spec) = setup();
        #[cfg(windows)]
        fn link(target: &Path, link: &Path) {
            let output = std::process::Command::new("cmd")
                .args(["/D", "/C", "mklink", "/J"])
                .arg(link.components().collect::<PathBuf>())
                .arg(target.components().collect::<PathBuf>())
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }
        #[cfg(not(windows))]
        fn link(target: &Path, link: &Path) {
            std::os::unix::fs::symlink(target, link).unwrap();
        }
        let alias = dir.path().join("alias");
        link(&spec.root, &alias);
        assert!(scan_dd_backup_root(&alias).is_err());
        let mut spec = spec;
        spec.output = alias.join("sub/new.zip");
        assert!(pack_dd_backup(&spec, &[]).is_err());
        assert!(!spec.root.join("sub").exists());
        link(dir.path(), &spec.root.join("Interface/AddOns/Raid/nested"));
        assert!(scan_dd_backup_root(&spec.root).is_err());
    }
}
