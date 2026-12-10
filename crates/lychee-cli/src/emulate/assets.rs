use super::{AssetFailureKind, MissingAsset, source};
use crate::error::{CliError, Result};
use bytes::Bytes;
use lychee_core::{ChannelId, ExitCode};
use lychee_data::{
    asset::{
        Blp2GpuFormat, TextureOptions, decode_blp2, extract_blp2_gpu_payload, inspect_blp2_header,
    },
    casc::{Data, FileSelection, Local, Locale},
};
use lychee_emulate::{FrameScene, SourceReadError};
use lychee_emulate_win::{
    render::D3D11UiRenderer,
    scene::{FrameScene as RenderScene, GpuTextureUpload, TextureMips},
};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

const MISSING_SLOT: u32 = 1;
const CACHE_SIZE: usize = 256;

type Failure = (AssetFailureKind, String);

fn failed(reason: impl ToString) -> Failure {
    (AssetFailureKind::Failed, reason.to_string())
}
fn missing(reason: impl ToString) -> Failure {
    (AssetFailureKind::Missing, reason.to_string())
}

fn numeric(key: &str) -> std::result::Result<Option<u32>, Failure> {
    let id = if let Some((scheme, id)) = key.split_once(':') {
        if !scheme.eq_ignore_ascii_case("filedataid") {
            return Err(failed("invalid texture URI"));
        }
        id
    } else if !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit()) {
        key
    } else {
        return Ok(None);
    };
    id.parse()
        .map(Some)
        .map_err(|_| failed("invalid FileDataID"))
}

fn candidates(rel: &str) -> impl Iterator<Item = String> + '_ {
    std::iter::once(rel.to_owned()).chain(
        ["blp", "tga", "png"]
            .into_iter()
            .filter(move |_| Path::new(rel).extension().is_none())
            .map(move |ext| format!("{rel}.{ext}")),
    )
}

fn loose(root: &Path, rel: &str) -> std::result::Result<Option<PathBuf>, Failure> {
    for name in candidates(rel) {
        match source::disk_file(root, &name) {
            Ok(p) => return Ok(Some(p)),
            Err(SourceReadError::NotFound) => {}
            Err(e) => return Err(failed(format!("{e:?}"))),
        }
    }
    Ok(None)
}

fn read_loose(path: &Path) -> std::result::Result<(Bytes, bool), Failure> {
    let tga = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("tga"));
    Ok((fs::read(path).map_err(failed)?.into(), tga))
}

fn sanitize_blp2_trailing_mips(raw: &[u8]) -> Option<Vec<u8>> {
    if raw.len() < 148 || !raw.starts_with(b"BLP2") {
        return None;
    }
    let w = u32::from_le_bytes(raw[12..16].try_into().ok()?);
    let h = u32::from_le_bytes(raw[16..20].try_into().ok()?);
    if w == 0 || h == 0 {
        return None;
    }
    let levels = (w.max(h).ilog2() as usize + 1).min(16);
    if levels >= 16 {
        return None;
    }
    let off_tail = &raw[20 + levels * 4..84];
    let sz_tail = &raw[84 + levels * 4..148];
    if off_tail.iter().all(|&b| b == 0) && sz_tail.iter().all(|&b| b == 0) {
        return None;
    }
    let mut cleaned = raw.to_vec();
    cleaned[20 + levels * 4..84].fill(0);
    cleaned[84 + levels * 4..148].fill(0);
    Some(cleaned)
}

fn decode(raw: &[u8], tga: bool) -> std::result::Result<GpuTextureUpload, Failure> {
    if raw.starts_with(b"BLP2") {
        let cleaned;
        let blp = match extract_blp2_gpu_payload(raw) {
            Ok(payload) => (raw, payload),
            Err(orig_err) => match sanitize_blp2_trailing_mips(raw) {
                Some(buf) => {
                    cleaned = buf;
                    let payload = extract_blp2_gpu_payload(&cleaned).map_err(failed)?;
                    (cleaned.as_slice(), payload)
                }
                None => return Err(failed(orig_err)),
            },
        };
        let (raw, payload) = blp;
        let mut mips = TextureMips {
            size: [payload.width, payload.height],
            levels: payload
                .mips
                .into_iter()
                .enumerate()
                .map(|(level, mip)| {
                    if mip.width != (payload.width >> level).max(1)
                        || mip.height != (payload.height >> level).max(1)
                    {
                        return Err(failed("non-contiguous BLP2 mip chain"));
                    }
                    Ok(mip.bytes)
                })
                .collect::<std::result::Result<_, _>>()?,
        };
        return Ok(match payload.format {
            Blp2GpuFormat::Bc1Srgb => GpuTextureUpload::Bc1Srgb(mips),
            Blp2GpuFormat::Bc2Srgb => GpuTextureUpload::Bc2Srgb(mips),
            Blp2GpuFormat::Bc3Srgb => GpuTextureUpload::Bc3Srgb(mips),
            Blp2GpuFormat::Rgba8 => {
                // The extractor decodes level zero for palette/BGRA. Decode each stored tail too.
                let count = inspect_blp2_header(raw)
                    .map_err(failed)?
                    .mip_count
                    .unwrap_or(1);
                for mipmap in 1..count {
                    mips.levels.push(
                        decode_blp2(
                            raw,
                            &TextureOptions {
                                mipmap,
                                ..Default::default()
                            },
                        )
                        .map_err(failed)?
                        .rgba,
                    );
                }
                GpuTextureUpload::Rgba8(mips)
            }
        });
    }
    let img = if tga {
        image::load_from_memory_with_format(raw, image::ImageFormat::Tga)
    } else {
        image::load_from_memory(raw)
    }
    .map_err(failed)?
    .into_rgba8();
    Ok(GpuTextureUpload::Rgba8(TextureMips {
        size: [img.width(), img.height()],
        levels: vec![img.into_raw()],
    }))
}

fn load_listfile() -> std::result::Result<HashMap<String, u32>, Failure> {
    let cache = crate::cache::cache_root().map_err(|e| failed(e.message))?;
    let mut map = HashMap::new();
    let mut insert = |name: &str, id| {
        let normalized = name.replace('\\', "/").to_ascii_lowercase();
        if normalized.starts_with("interface/") {
            map.insert(normalized, id);
        }
    };
    let ids = cache.join("listfile/db2-ids.json");
    if ids.is_file() {
        #[derive(serde::Deserialize)]
        struct Index {
            entries: HashMap<String, u32>,
        }
        let index: Index =
            serde_json::from_reader(fs::File::open(ids).map_err(failed)?).map_err(failed)?;
        for (path, id) in index.entries {
            insert(&path, id);
        }
    }
    if let Some(path) = lychee_data::remote::cached_listfile(&cache).map_err(failed)? {
        // Use the canonical CSV reader (BOM, comma/semicolon, quoted paths), without publishing an index.
        let rows = lychee_data::remote::search_listfile(
            None,
            &path,
            lychee_data::listfile::Format::CommunityCsv,
            &lychee_data::listfile::Query {
                query: Some("interface/".into()),
                limit: usize::MAX,
                ..Default::default()
            },
        )
        .map_err(failed)?;
        for row in rows.entries {
            insert(&row.path, row.id);
        }
    }
    Ok(map)
}

struct Slot {
    id: u32,
    last_used: u64,
}

pub(super) struct CascAssets {
    channel: ChannelId,
    selection: FileSelection,
    client: Option<PathBuf>,
    data: OnceLock<std::result::Result<Data<Local>, Failure>>,
}

impl CascAssets {
    pub(super) fn new(channel: ChannelId, locale: &str) -> Self {
        Self {
            channel,
            selection: Locale::parse(locale)
                .map(FileSelection::with_locale)
                .unwrap_or_default(),
            client: crate::cache::discover_wow_root().and_then(|p| p.canonicalize().ok()),
            data: OnceLock::new(),
        }
    }

    fn data(&self) -> std::result::Result<&Data<Local>, Failure> {
        self.data
            .get_or_init(|| {
                super::open_asset_casc(self.client.as_deref(), self.channel.as_str())
                    .map_err(failed)
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    pub(super) fn read_casc_file(&self, id: u32) -> std::result::Result<Bytes, Failure> {
        let data = self.data()?;
        crate::run(async { Ok(data.file(id, self.selection).await) })
            .map_err(|e| failed(e.message))?
            .map_err(|e| match e {
                lychee_data::Error::Missing(_) => missing(e),
                _ => failed(e),
            })
    }

    #[cfg(feature = "emulate-gui")]
    pub(super) fn db2(&self, id: u32) -> Option<lychee_data::db2::Db2> {
        let data = self.data().ok()?;
        crate::run(async { Ok(data.db2(id, self.selection).await?) }).ok()
    }
}

pub(super) struct AssetTextureResolver {
    casc: CascAssets,
    list: OnceLock<std::result::Result<HashMap<String, u32>, Failure>>,
    generation: Option<u64>,
    tick: u64,
    dimensions: std::cell::RefCell<HashMap<String, Option<[u32; 2]>>>,
    slots: HashMap<blake3::Hash, Slot>,
    aliases: HashMap<String, std::result::Result<blake3::Hash, Failure>>,
    placeholder_uploaded: bool,
    pub missing: Vec<MissingAsset>,
}

impl AssetTextureResolver {
    pub fn new(channel: ChannelId, locale: &str) -> Self {
        Self {
            casc: CascAssets::new(channel, locale),
            list: OnceLock::new(),
            generation: None,
            tick: 0,
            dimensions: Default::default(),
            slots: HashMap::new(),
            aliases: HashMap::new(),
            missing: Vec::new(),
            placeholder_uploaded: false,
        }
    }

    #[cfg(feature = "emulate-gui")]
    pub fn generation(&self) -> Option<u64> {
        self.generation
    }

    fn read(
        &self,
        key: &str,
        roots: &BTreeMap<String, PathBuf>,
    ) -> std::result::Result<(Bytes, bool), Failure> {
        if let Some(id) = numeric(key)? {
            return self.casc.read_casc_file(id).map(|bytes| (bytes, false));
        }
        let path = source::relative_path(key).map_err(|e| failed(format!("{e:?}")))?;
        let lower = path.to_ascii_lowercase();
        if lower.starts_with("interface/addons/") {
            let (owner, rel) = path["Interface/AddOns/".len()..]
                .split_once('/')
                .ok_or_else(|| failed("incomplete addon path"))?;
            if let Some((_, root)) = roots.iter().find(|(n, _)| n.eq_ignore_ascii_case(owner)) {
                let file =
                    loose(root, rel)?.ok_or_else(|| missing("file absent from mounted addon"))?;
                return read_loose(&file);
            }
            if !owner.to_ascii_lowercase().starts_with("blizzard_") {
                return Err(missing("addon is not mounted"));
            }
        } else if !lower.starts_with("interface/") {
            let mut result = None;
            for root in roots.values() {
                if let Some(found) = loose(root, &path)?
                    && result.replace(found).is_some()
                {
                    return Err(failed("relative texture matches multiple mounted addons"));
                }
            }
            return read_loose(
                &result.ok_or_else(|| missing("relative texture absent from mounted addons"))?,
            );
        }
        if let Some(client) = &self.casc.client {
            let dir = client.join(super::wow_flavor_folder(self.casc.channel));
            if dir.is_dir()
                && let Some(found) = loose(
                    &source::contained(client, &dir).map_err(|e| failed(format!("{e:?}")))?,
                    &path,
                )?
            {
                return read_loose(&found);
            }
        }
        let list = self
            .list
            .get_or_init(load_listfile)
            .as_ref()
            .map_err(Clone::clone)?;
        let id = candidates(&lower)
            .find_map(|p| list.get(&p))
            .ok_or_else(|| missing("no FileDataID in the local listfile"))?;
        self.casc.read_casc_file(*id).map(|bytes| (bytes, false))
    }

    fn texture(
        &mut self,
        key: &str,
        roots: &BTreeMap<String, PathBuf>,
        upload: &mut impl FnMut(u32, &GpuTextureUpload) -> std::result::Result<(), String>,
    ) -> std::result::Result<u32, Failure> {
        if let Some(alias) = self.aliases.get(key) {
            let hash = alias.as_ref().map_err(Clone::clone)?;
            if let Some(slot) = self.slots.get_mut(hash) {
                slot.last_used = self.tick;
                return Ok(slot.id);
            }
        }
        let (bytes, tga) = self.read(key, roots)?;
        let hash = blake3::hash(&bytes);
        if let Some(slot) = self.slots.get_mut(&hash) {
            self.aliases.insert(key.into(), Ok(hash));
            slot.last_used = self.tick;
            return Ok(slot.id);
        }
        let texture = decode(&bytes, tga)?;
        // Active frame slots are pinned, including inline icons and masks that draw later.
        let evict = (self.slots.len() >= CACHE_SIZE)
            .then(|| {
                self.slots
                    .iter()
                    .filter(|(_, s)| s.last_used != self.tick)
                    .min_by_key(|(_, s)| (s.last_used, s.id))
                    .map(|(&h, s)| (h, s.id))
            })
            .flatten();
        let id = evict.map_or(self.slots.len() as u32 + 2, |(_, id)| id);
        upload(id, &texture).map_err(failed)?;
        if let Some((old, _)) = evict {
            self.slots.remove(&old);
        }
        self.slots.insert(
            hash,
            Slot {
                id,
                last_used: self.tick,
            },
        );
        self.aliases.insert(key.to_owned(), Ok(hash));
        Ok(id)
    }

    fn bindings(
        &mut self,
        paths: &[String],
        roots: &BTreeMap<String, PathBuf>,
        generation: u64,
        mut upload: impl FnMut(u32, &GpuTextureUpload) -> std::result::Result<(), String>,
    ) -> Result<Vec<u32>> {
        if self.generation != Some(generation) {
            self.aliases.clear();
            self.generation = Some(generation);
        }
        self.tick += 1;
        self.missing.clear();
        let mut ids = Vec::with_capacity(paths.len());
        for key in paths {
            match self.texture(key, roots, &mut upload) {
                Ok(id) => ids.push(id),
                Err((kind, reason)) => {
                    self.aliases
                        .insert(key.clone(), Err((kind, reason.clone())));
                    self.missing.push(MissingAsset {
                        texture: key.clone(),
                        kind,
                        reason,
                    });
                    if !self.placeholder_uploaded {
                        let placeholder = GpuTextureUpload::Rgba8(TextureMips {
                            size: [1, 1],
                            levels: vec![vec![0; 4]],
                        });
                        upload(MISSING_SLOT, &placeholder)
                            .map_err(|e| CliError::new(ExitCode::Internal, e))?;
                        self.placeholder_uploaded = true;
                    }
                    ids.push(MISSING_SLOT);
                }
            }
        }
        Ok(ids)
    }

    pub fn snapshot(
        &mut self,
        session: &lychee_emulate::EmulateSession,
        roots: &BTreeMap<String, PathBuf>,
    ) -> FrameScene {
        if self.generation != Some(session.generation()) {
            self.dimensions.get_mut().clear();
        }
        struct Lookup<'a> {
            resolver: &'a AssetTextureResolver,
            roots: &'a BTreeMap<String, PathBuf>,
            paths: Vec<String>,
            slots: HashMap<String, u32>,
        }
        impl lychee_emulate::scene_emit::SceneTextureLookup for Lookup<'_> {
            fn resolve(&mut self, key: &str) -> Option<u32> {
                Some(*self.slots.entry(key.to_owned()).or_insert_with(|| {
                    self.paths.push(key.into());
                    self.paths.len() as u32
                }))
            }
            fn dimensions(&self, slot: u32) -> Option<[u32; 2]> {
                let key = self.paths.get(slot.checked_sub(1)? as usize)?;
                *self
                    .resolver
                    .dimensions
                    .borrow_mut()
                    .entry(key.clone())
                    .or_insert_with(|| {
                        let (raw, tga) = self.resolver.read(key, self.roots).ok()?;
                        if raw.starts_with(b"BLP2") {
                            let header = inspect_blp2_header(&raw).ok()?;
                            return Some([header.width, header.height]);
                        }
                        let format = if tga {
                            image::ImageFormat::Tga
                        } else {
                            image::guess_format(&raw).ok()?
                        };
                        let (w, h) =
                            image::ImageReader::with_format(std::io::Cursor::new(raw), format)
                                .into_dimensions()
                                .ok()?;
                        Some([w, h])
                    })
            }
        }
        let mut lookup = Lookup {
            resolver: self,
            roots,
            paths: Vec::new(),
            slots: HashMap::new(),
        };
        let mut scene = session.snapshot_visual_scene_with_resolver(&mut lookup);
        scene.texture_table = lookup.paths;
        scene
    }

    pub fn upload_scene(
        &mut self,
        scene: &FrameScene,
        out: &mut RenderScene,
        roots: &BTreeMap<String, PathBuf>,
        renderer: &mut D3D11UiRenderer,
    ) -> Result<()> {
        let ids = self.bindings(&scene.texture_table, roots, scene.generation, |id, t| {
            renderer.upload(id, t).map_err(|e| e.to_string())
        })?;
        let remap = |id: u32| {
            id.checked_sub(1)
                .and_then(|i| ids.get(i as usize))
                .copied()
                .ok_or_else(|| CliError::protocol(format!("invalid scene texture reference {id}")))
        };
        for run in &mut out.runs {
            run.texture_srv_id = run.texture_srv_id.map(remap).transpose()?;
            run.mask0_srv_id = run.mask0_srv_id.map(remap).transpose()?;
            run.mask1_srv_id = run.mask1_srv_id.map(remap).transpose()?;
            run.mask2_srv_id = run.mask2_srv_id.map(remap).transpose()?;
        }
        for icon in out.text.iter_mut().flat_map(|run| &mut run.inline_icons) {
            icon.texture_srv_id = remap(icon.texture_srv_id)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tga(pixel: [u8; 3]) -> Vec<u8> {
        let mut buf = vec![0; 18];
        buf[2] = 2;
        buf[12] = 1;
        buf[14] = 1;
        buf[16] = 24;
        buf.extend(pixel);
        buf
    }

    #[test]
    fn full_mip_chains_survive_bc_and_rgba_uploads() {
        for (encoding, depth, subtype, top, tail) in [
            (2, 0, 0, 8usize, 8usize),
            (2, 8, 1, 16, 16),
            (2, 8, 7, 16, 16),
            (3, 8, 0, 64, 16),
        ] {
            let mut raw = vec![0; 148 + top + tail];
            raw[..4].copy_from_slice(b"BLP2");
            raw[4] = 1;
            raw[8..12].copy_from_slice(&[encoding, depth, subtype, 1]);
            raw[12] = 4;
            raw[16] = 4;
            raw[20..24].copy_from_slice(&148u32.to_le_bytes());
            raw[24..28].copy_from_slice(&(148 + top as u32).to_le_bytes());
            raw[84..88].copy_from_slice(&(top as u32).to_le_bytes());
            raw[88..92].copy_from_slice(&(tail as u32).to_le_bytes());
            raw[148..148 + top].fill(37);
            raw[148 + top..].fill(91);
            let (actual, mips) = match decode(&raw, false).unwrap() {
                GpuTextureUpload::Bc1Srgb(m) => ((2, 0, 0), m),
                GpuTextureUpload::Bc2Srgb(m) => ((2, 8, 1), m),
                GpuTextureUpload::Bc3Srgb(m) => ((2, 8, 7), m),
                GpuTextureUpload::Rgba8(m) => ((3, 8, 0), m),
            };
            assert_eq!(actual, (encoding, depth, subtype));
            assert_eq!(mips.size, [4, 4]);
            assert_eq!(mips.levels, vec![vec![37; top], vec![91; tail]]);
        }
        // Trailing garbage beyond the 1x1 mip slot (seen in real addon BLP2 exporters) is ignored.
        let mut raw = vec![0; 148 + 16 + 16 + 16];
        raw[..4].copy_from_slice(b"BLP2");
        raw[4] = 1;
        raw[8..12].copy_from_slice(&[2, 8, 1, 1]);
        raw[12..16].copy_from_slice(&4u32.to_le_bytes());
        raw[16..20].copy_from_slice(&4u32.to_le_bytes());
        for (i, (off, sz)) in [(148u32, 16u32), (164, 16), (180, 16)]
            .into_iter()
            .enumerate()
        {
            raw[20 + i * 4..24 + i * 4].copy_from_slice(&off.to_le_bytes());
            raw[84 + i * 4..88 + i * 4].copy_from_slice(&sz.to_le_bytes());
        }
        let raw_len = raw.len() as u32;
        raw[20 + 3 * 4..24 + 3 * 4].copy_from_slice(&raw_len.to_le_bytes());
        raw[84 + 3 * 4..88 + 3 * 4].copy_from_slice(&4294964732u32.to_le_bytes());
        let GpuTextureUpload::Bc2Srgb(mips) = decode(&raw, false).unwrap() else {
            panic!("expected BC2");
        };
        assert_eq!(mips.size, [4, 4]);
        assert_eq!(mips.levels.len(), 3);
    }

    #[test]
    fn binds_by_content_across_slot_reorders_and_retry_after_reload() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("White.TGA"), tga([255; 3])).unwrap();
        fs::write(temp.path().join("Broken.tga"), []).unwrap();
        let roots = BTreeMap::from([("UI".into(), temp.path().canonicalize().unwrap())]);
        let mut resolver = AssetTextureResolver::new(ChannelId::Retail, "enUS");
        let mut uploads = Vec::new();
        let paths = [
            "Interface\\AddOns\\UI\\white",
            "White.TGA",
            "gone",
            "broken.tga",
            "../outside",
        ]
        .map(String::from);
        let ids = resolver
            .bindings(&paths, &roots, 1, |id, t| {
                let GpuTextureUpload::Rgba8(m) = t else {
                    panic!("unexpected format")
                };
                uploads.push((id, m.levels[0].clone()));
                Ok(())
            })
            .unwrap();
        assert_eq!(uploads.len(), 2);
        assert_eq!(uploads[0].1, [255; 4]);
        assert_eq!(uploads[1], (MISSING_SLOT, vec![0; 4]));
        assert_eq!(ids, [2, 2, 1, 1, 1]);
        assert_eq!(
            resolver.missing.iter().map(|m| m.kind).collect::<Vec<_>>(),
            [
                AssetFailureKind::Missing,
                AssetFailureKind::Failed,
                AssetFailureKind::Failed
            ]
        );
        let reordered = [paths[2].clone(), paths[0].clone()];
        assert_eq!(
            resolver
                .bindings(&reordered, &roots, 1, |_, _| panic!("redundant upload"))
                .unwrap(),
            [1, 2]
        );
        fs::write(temp.path().join("gone.TGA"), tga([0, 0, 255])).unwrap();
        let mut uploads = 0;
        let ids = resolver
            .bindings(&reordered, &roots, 2, |_, _| {
                uploads += 1;
                Ok(())
            })
            .unwrap();
        assert_eq!((ids, uploads), (vec![3, 2], 1));
        assert!(resolver.missing.is_empty());
        assert_eq!(numeric("136477"), Ok(Some(136477)));
        assert_eq!(numeric("filedataid:136430"), Ok(Some(136430)));
    }
}
