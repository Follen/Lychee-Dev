use super::{assets::AssetTextureResolver, source::SnapshotSourceLayer};
use lychee_core::{ChannelId, resolve_channel};
use lychee_emulate::*;
use lychee_emulate_win::{adapter, render::D3D11UiRenderer};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

const ADDON: &str = "Blizzard_Minimap";
const TOC: &str = "Interface/AddOns/Blizzard_Minimap/Blizzard_Minimap.toc";
const XML: &str = "Interface/AddOns/Blizzard_Minimap/Mainline/Minimap.xml";

// Narrow the boot manifest to the XML under test. The snapshot still supplies its complete
// bytes and the actual Minimap handler. Full Base UI startup belongs to the product boot tests.
struct MinimapModule {
    snapshot: SnapshotSourceLayer,
}
impl SourceLayer for MinimapModule {
    fn list_addon_dirs(&self, origin: SourceOrigin) -> Vec<String> {
        if origin == SourceOrigin::Blizzard {
            vec![ADDON.into()]
        } else {
            vec![]
        }
    }
    fn list_addon_tocs(&self, _: SourceOrigin, name: &str) -> Vec<String> {
        if name == ADDON {
            vec![TOC.into()]
        } else {
            vec![]
        }
    }
    fn layer_digest(&self) -> String {
        self.snapshot.layer_digest()
    }
    fn resolve_case_insensitive(&self, origin: SourceOrigin, path: &str) -> Option<String> {
        [XML, TOC]
            .into_iter()
            .find(|p| p.eq_ignore_ascii_case(path))
            .map(str::to_owned)
            .or_else(|| self.snapshot.resolve_case_insensitive(origin, path))
    }
    fn read_file(&self, origin: SourceOrigin, path: &str) -> Option<Arc<[u8]>> {
        const FIXTURE: &[u8] = br#"<Ui>
            <Minimap name="Minimap" parent="UIParent" mixin="MinimapMixin">
                <Size x="198" y="198"/>
                <Anchors><Anchor point="CENTER"/></Anchors>
                <Scripts><OnLoad method="OnLoad"/></Scripts>
            </Minimap>
        </Ui>"#;
        match path {
            TOC => Some(Arc::from(&b"Mainline/Minimap.xml"[..])),
            XML if self.snapshot.snapshot_commit().is_none() => Some(Arc::from(FIXTURE)),
            _ => self.snapshot.read_file(origin, path),
        }
    }
}
fn synthetic_tga(path: &Path, mask: bool) {
    let mut bytes = vec![0u8; 18];
    bytes[2] = 2;
    bytes[12] = 32;
    bytes[14] = 32;
    bytes[16] = 32;
    bytes[17] = 0x28;
    for y in 0..32 {
        for x in 0..32 {
            let v = if (x - 16) * (x - 16) + (y - 16) * (y - 16) < 225 {
                255
            } else {
                0
            };
            bytes.extend(if mask {
                [v, v, v, 255]
            } else {
                [63, (x * 6) as u8, (y * 6) as u8, 255]
            });
        }
    }
    fs::write(path, bytes).unwrap()
}
fn rurutia(temp: &Path) -> (PathBuf, bool) {
    let suffix = Path::new("_retail_/Interface/AddOns/RurutiaSuite");
    let candidates = crate::cache::discover_wow_root()
        .into_iter()
        .chain([PathBuf::from(r"D:\Game\World of Warcraft")]);
    if let Some(root) = candidates.map(|r| r.join(suffix)).find(|r| {
        r.join("Media/icon.tga").is_file() && r.join("Media/LauncherCircleMask.tga").is_file()
    }) {
        return (root.canonicalize().unwrap(), true);
    }
    let root = temp.join("RurutiaSuite");
    fs::create_dir_all(root.join("Media")).unwrap();
    synthetic_tga(&root.join("Media/icon.tga"), false);
    synthetic_tga(&root.join("Media/LauncherCircleMask.tga"), true);
    (root.canonicalize().unwrap(), false)
}
#[test]
fn minimap_xml_click_and_masked_rurutia_tga_warp_readback() {
    let spec = resolve_channel("retail").unwrap();
    let layer = SnapshotSourceLayer::open(&crate::cache::cache_root().unwrap(), &spec).unwrap();
    let commit = layer
        .snapshot_commit()
        .unwrap_or("synthetic XML")
        .to_owned();
    let profile = layer.profile(&spec, "zhCN", None);
    let on_load = if layer.snapshot_commit().is_some() {
        let bytes = layer
            .read_file_checked(
                SourceOrigin::Blizzard,
                "Interface/AddOns/Blizzard_Minimap/Mainline/Minimap.lua",
            )
            .unwrap();
        let source = std::str::from_utf8(&bytes).unwrap();
        let start = source.find("function MinimapMixin:OnLoad(").unwrap();
        let end = source[start..].find("\nend").unwrap() + 4;
        source[start..start + end].to_owned()
    } else {
        "function MinimapMixin:OnLoad() self:RegisterEvent('MINIMAP_UPDATE_ZOOM') end".into()
    };
    let mut env = WowLuaEnv::new(
        SimState::new(
            profile,
            Arc::new(MinimapModule { snapshot: layer }),
            Arc::new(NullDataProvider),
            Rc::new(FallbackTextMeasurer),
            Arc::new(FallbackIntlProvider),
        )
        .unwrap(),
    )
    .unwrap();
    env.resize(UiSize {
        width: 640.,
        height: 480.,
    })
    .unwrap();
    env.exec("MinimapMixin={};assert(Minimap==nil)").unwrap();
    env.exec(&on_load).unwrap();
    env.load_addon(ADDON).unwrap();
    env.exec(r#"local m=Minimap
    assert(m:IsEventRegistered("MINIMAP_UPDATE_ZOOM"))
    local b=CreateFrame('Button','LauncherProof',m);b:SetFrameStrata('TOOLTIP');b:SetSize(40,40);b:SetPoint('CENTER',m,'CENTER')
    local icon=b:CreateTexture(nil,'ARTWORK');icon:SetAllPoints();icon:SetTexture([[Interface\AddOns\RurutiaSuite\Media\icon.tga]])
    local mask=b:CreateMaskTexture();mask:SetAllPoints();mask:SetTexture([[Interface\AddOns\RurutiaSuite\Media\LauncherCircleMask.tga]]);icon:AddMaskTexture(mask)
    b:RegisterForClicks('LeftButtonUp');b:SetScript('OnClick',function(self,button) assert(self:GetParent()==m and button=='LeftButton');clicks=(clicks or 0)+1 end)"#).unwrap();
    let scene = env.emit_scene_interned();
    let target = scene
        .hit_regions
        .iter()
        .find(|r| r.name.as_deref() == Some("LauncherProof"))
        .unwrap()
        .rect;
    let m = env
        .state
        .borrow()
        .widgets
        .get_by_name("Minimap")
        .unwrap()
        .layout_rect
        .unwrap();
    assert_eq!((m.width, m.height), (198., 198.));
    assert!(
        target.x >= 0.
            && target.y >= 0.
            && target.x + target.width <= 640.
            && target.y + target.height <= 480.,
        "{target:?}"
    );
    let center = UiPoint {
        x: target.x + 20.,
        y: target.y + 20.,
    };
    assert!(
        env.dispatch_input(&HostInputEvent::MouseClick {
            button: MouseButton::Left,
            x: center.x,
            y: center.y
        })
        .unwrap()
    );
    env.exec("assert(clicks==1)").unwrap();
    let temp = tempfile::tempdir().unwrap();
    let (root, real) = rurutia(temp.path());
    let roots = BTreeMap::from([("RurutiaSuite".to_owned(), root.clone())]);
    let mut resolver = AssetTextureResolver::new(ChannelId::Retail, "zhCN");
    let mut gpu = D3D11UiRenderer::new_warp([640, 480]).unwrap();
    let font =
        fs::read(PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("Fonts/segoeui.ttf"))
            .unwrap();
    for name in scene
        .strata_batches
        .iter()
        .flat_map(|b| &b.text_runs)
        .map(|r| r.font_key.as_str())
        .collect::<BTreeSet<_>>()
    {
        gpu.load_font(name, &font).unwrap();
    }
    let mut draw = |scene: &FrameScene| {
        let mut out = adapter::to_render_scene(scene);
        resolver
            .upload_scene(scene, &mut out, &roots, &mut gpu)
            .unwrap();
        assert!(
            resolver
                .missing
                .iter()
                .all(|m| !m.texture.contains("RurutiaSuite")),
            "ROI used a missing asset"
        );
        adapter::align_text_runs_with_renderer(scene, &mut out, &gpu);
        gpu.render(&out).unwrap();
        gpu.readback_rgba8().unwrap()
    };
    let full = draw(&scene);
    env.exec("LauncherProof:Hide()").unwrap();
    let background = draw(&env.emit_scene_interned());
    let at = |bytes: &[u8], x: usize, y: usize| -> [u8; 4] {
        let i = ((target.y.round() as usize + y) * 640 + target.x.round() as usize + x) * 4;
        bytes[i..i + 4].try_into().unwrap()
    };
    for (x, y) in [(0, 0), (39, 0), (39, 39), (0, 39)] {
        assert_eq!(at(&full, x, y), at(&background, x, y), "{x},{y}");
    }
    let mut colors = BTreeSet::new();
    for y in 10..30 {
        for x in 10..30 {
            let pixel = at(&full, x, y);
            if pixel != at(&background, x, y) && pixel[..3] != [255; 3] {
                colors.insert(pixel);
            }
        }
    }
    assert!(
        colors.len() > 8,
        "only {} distinct interior colors",
        colors.len()
    );
    eprintln!(
        "Retail {commit}, {} TGA files at {}, Minimap {m:?}, button {target:?}, center click fired, 4/4 corners matched, {} distinct interior colors",
        if real { "real" } else { "synthetic" },
        root.display(),
        colors.len()
    );
}
