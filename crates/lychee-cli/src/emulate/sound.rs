use super::{assets::CascAssets, source};
use arrow::{
    array::{Array, Float64Array, UInt32Array},
    compute::cast,
    datatypes::DataType,
};
use lychee_core::ChannelId;
use lychee_data::{db2, dbd, listfile, remote};
use lychee_emulate::{EmulateSession, SoundRequest};
use lychee_emulate_win::audio::AudioEngine;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
};

type Kits = BTreeMap<u32, Vec<(u32, f32)>>;

fn load_kits(assets: &CascAssets) -> Option<Kits> {
    let cache = lychee_core::safe_cache_output_path(&crate::cache::cache_root().ok()?).ok()?;
    let index: Option<serde_json::Value> = fs::File::open(cache.join("listfile/db2-ids.json"))
        .ok()
        .and_then(|file| serde_json::from_reader(file).ok());
    let fdid = index
        .as_ref()
        .and_then(|idx| idx["entries"]["soundkitentry"].as_u64())
        .and_then(|id| u32::try_from(id).ok())
        .unwrap_or(1237435);
    let db = assets.db2(fdid)?;
    let dbd = crate::run(async {
        Ok(remote::ensure_dbd(&cache, "SoundKitEntry", remote::DbdRefresh::Cached).await?)
    })
    .ok()?;
    let doc = dbd::parse(&fs::read_to_string(dbd).ok()?).ok()?;
    let def = doc.select(Some(db.metadata().layout_hash), None).ok()?;
    let projection = ["SoundKitID", "FileDataID", "Volume"]
        .map(|key| def.column(key))
        .into_iter()
        .collect::<Option<Vec<_>>>()?;
    let table = db.bind(def.clone()).ok()?;
    let (rows, _) = table
        .scan_with_gaps(
            &db2::Scan {
                projection: Some(projection),
                ..Default::default()
            },
            false,
        )
        .ok()?;
    let kits = cast(rows.column(0), &DataType::UInt32).ok()?;
    let files = cast(rows.column(1), &DataType::UInt32).ok()?;
    let volumes = cast(rows.column(2), &DataType::Float64).ok()?;
    let kits = kits.as_any().downcast_ref::<UInt32Array>()?;
    let files = files.as_any().downcast_ref::<UInt32Array>()?;
    let volumes = volumes.as_any().downcast_ref::<Float64Array>()?;
    let mut result = Kits::new();
    for ((kit, file), volume) in kits.iter().zip(files).zip(volumes) {
        if let (Some(kit), Some(file), Some(volume)) = (kit, file, volume) {
            result.entry(kit).or_default().push((file, volume as f32));
        }
    }
    Some(result)
}

fn sound_path(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|ext| {
        ["ogg", "mp3", "wav"]
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e))
    })
}

fn sound_listfile() -> Option<HashMap<String, u32>> {
    let path = remote::cached_listfile(&crate::cache::cache_root().ok()?).ok()??;
    let rows = remote::search_listfile(
        None,
        &path,
        listfile::Format::CommunityCsv,
        &listfile::Query {
            query: Some("sound/".into()),
            limit: usize::MAX,
            ..Default::default()
        },
    )
    .ok()?;
    Some(
        rows.entries
            .into_iter()
            .filter(|row| sound_path(&row.path))
            .map(|row| (row.path.replace('\\', "/").to_ascii_lowercase(), row.id))
            .collect(),
    )
}

struct SoundFiles {
    assets: CascAssets,
    roots: BTreeMap<String, PathBuf>,
    list: std::cell::OnceCell<Option<HashMap<String, u32>>>,
    kits: std::cell::OnceCell<Option<Kits>>,
}

impl SoundFiles {
    fn file(&self, file: &str) -> Option<Vec<u8>> {
        if let Ok(id) = file.parse::<u32>() {
            return Some(self.assets.read_casc_file(id).ok()?.to_vec());
        }
        let path = source::relative_path(file).ok()?;
        if !sound_path(&path) {
            return None;
        }
        let lower = path.to_ascii_lowercase();
        if lower.starts_with("sound/") {
            let id = self
                .list
                .get_or_init(sound_listfile)
                .as_ref()?
                .get(&lower)?;
            return Some(self.assets.read_casc_file(*id).ok()?.to_vec());
        }
        let disk = if lower.starts_with("interface/addons/") {
            let (owner, rel) = path["interface/addons/".len()..].split_once('/')?;
            let (_, root) = self.roots.iter().find(|(name, root)| {
                name.eq_ignore_ascii_case(owner)
                    || root
                        .file_name()
                        .is_some_and(|n| n.eq_ignore_ascii_case(owner))
            })?;
            source::disk_file(root, rel).ok()?
        } else {
            let mut matches = self
                .roots
                .values()
                .filter_map(|root| source::disk_file(root, &path).ok());
            let first = matches.next()?;
            if matches.next().is_some() {
                return None;
            }
            first
        };
        fs::read(disk).ok()
    }

    fn resolve(&self, req: &SoundRequest) -> Option<(Vec<u8>, f32)> {
        if let Some(file) = &req.file {
            return Some((self.file(file)?, 1.));
        }
        let entries = self
            .kits
            .get_or_init(|| load_kits(&self.assets))
            .as_ref()?
            .get(&req.sound_kit_id?)?;
        let &(id, volume) = entries.get(req.handle as usize % entries.len())?;
        Some((self.assets.read_casc_file(id).ok()?.to_vec(), volume))
    }
}

struct Loaded {
    generation: u64,
    handle: u32,
    clip: Option<(Vec<u8>, f32)>,
}

/// The UI owns cancellation and delivery; only the loader opens or reads sound assets.
pub(super) struct SoundAssetResolver {
    engine: AudioEngine,
    requests: mpsc::SyncSender<(u64, SoundRequest, f32)>,
    ready: mpsc::Receiver<Loaded>,
    pending: std::collections::BTreeSet<u32>,
    generation: u64,
}

impl SoundAssetResolver {
    pub(super) fn new(
        channel: ChannelId,
        locale: String,
        roots: BTreeMap<String, PathBuf>,
        generation: u64,
    ) -> Self {
        let (requests, work) = mpsc::sync_channel::<(u64, SoundRequest, f32)>(32);
        let (done, ready) = mpsc::sync_channel(4);
        let _ = std::thread::Builder::new()
            .name("lychee-sound-assets".into())
            .spawn(move || {
                let files = SoundFiles {
                    assets: CascAssets::new(channel, &locale),
                    roots,
                    list: Default::default(),
                    kits: Default::default(),
                };
                for (generation, req, gain) in work {
                    let clip = files
                        .resolve(&req)
                        .map(|(bytes, volume)| (bytes, volume * gain));
                    if done
                        .send(Loaded {
                            generation,
                            handle: req.handle,
                            clip,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
        Self {
            engine: AudioEngine::new(),
            requests,
            ready,
            pending: Default::default(),
            generation,
        }
    }

    pub(super) fn tick(&mut self, session: &mut EmulateSession) {
        if self.generation != session.generation() {
            self.engine.stop_all();
            self.pending.clear();
            self.generation = session.generation();
        }
        for req in session.take_pending_sounds() {
            let handle = req.handle;
            let gain = session.sound_gain(&req.channel);
            if gain > 0. && self.requests.try_send((self.generation, req, gain)).is_ok() {
                self.pending.insert(handle);
            }
        }
        for handle in session.take_stopped_sounds() {
            self.pending.remove(&handle);
            self.engine.stop(handle);
        }
        while let Ok(loaded) = self.ready.try_recv() {
            if loaded.generation == self.generation
                && self.pending.remove(&loaded.handle)
                && let Some((bytes, gain)) = loaded.clip
            {
                self.engine.play_bytes(loaded.handle, bytes, gain);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires local retail CASC, SoundKitEntry DBD, and the community listfile"]
    fn retail_kit_file_and_named_asset_decode_to_the_same_samples() {
        let files = SoundFiles {
            assets: CascAssets::new(ChannelId::Retail, "enUS"),
            roots: Default::default(),
            list: Default::default(),
            kits: Default::default(),
        };
        // Prefer a short interface cue that a local client normally has installed.
        let kits = files
            .kits
            .get_or_init(|| load_kits(&files.assets))
            .as_ref()
            .expect("SoundKitEntry rows");
        let list = files
            .list
            .get_or_init(sound_listfile)
            .as_ref()
            .expect("community sound paths");
        let interface: HashMap<_, _> = list
            .iter()
            .filter(|(name, _)| name.starts_with("sound/interface/"))
            .map(|(p, id)| (*id, p))
            .collect();
        for (&kit, entries) in kits {
            for (handle, (id, volume)) in entries.iter().enumerate() {
                let Some(path) = interface.get(id) else {
                    continue;
                };
                let req = SoundRequest {
                    handle: handle as u32,
                    sound_kit_id: Some(kit),
                    file: None,
                    channel: "SFX".into(),
                };
                let Some((bytes, gain)) = files.resolve(&req) else {
                    continue;
                };
                let Ok(samples) = lychee_emulate_win::audio::decode_audio_to_stereo_48k(&bytes)
                else {
                    continue;
                };
                assert_eq!(gain, *volume);
                assert!(!samples.is_empty());
                assert_eq!(files.file(path).unwrap(), bytes);
                assert_eq!(files.file(&id.to_string()).unwrap(), bytes);
                println!(
                    "kit={kit} fdid={id} path={path} gain={gain} stereo_frames={}",
                    samples.len() / 2
                );
                return;
            }
        }
        panic!("no locally decodable interface sound referred to by SoundKitEntry");
    }
}
