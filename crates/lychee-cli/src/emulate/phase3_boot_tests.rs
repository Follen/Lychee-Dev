use super::{ClientDataProvider, source::SnapshotSourceLayer};
use lychee_core::resolve_channel;
use lychee_emulate::*;
use lychee_emulate_win::WinIcuIntlProvider;
use std::{path::Path, rc::Rc, sync::Arc, time::Instant};

fn open(channel: &str, mount: Option<&Path>) -> WowLuaEnv {
    let spec = resolve_channel(channel).unwrap();
    let mut source =
        SnapshotSourceLayer::open(&crate::cache::cache_root().unwrap(), &spec).unwrap();
    assert!(
        source.snapshot_commit().is_some(),
        "{channel}: missing bound snapshot"
    );
    let profile = source.profile(&spec, "zhCN", None);
    if let Some(toc) = mount {
        source
            .mount(toc, None, &spec, profile.interface_version)
            .unwrap();
    }
    let state = SimState::new(
        profile,
        Arc::new(source),
        ClientDataProvider::shared(channel, "zhCN"),
        Rc::new(FallbackTextMeasurer),
        Arc::new(WinIcuIntlProvider),
    )
    .unwrap();
    assert_eq!(state.boot_mode, BlizzardBootMode::FullGame);
    WowLuaEnv::new(state).unwrap()
}

#[test]
#[ignore = "requires local WoW client and cached channel snapshots"]
fn phase3_six_product_game_boot() {
    let mut failures = Vec::new();
    for channel in [
        "retail",
        "forever",
        "classic",
        "titan",
        "anniversary",
        "classic-era",
    ] {
        let start = Instant::now();
        let mut env = open(channel, None);
        let result = env.boot();
        let s = env.state.borrow();
        let loaded = s
            .addons
            .iter()
            .filter(|a| s.addons.is_loaded(&a.name))
            .count();
        let has_ui_parent = s
            .addons
            .get("Blizzard_UIParent")
            .is_some_and(|a| a.manifest.allowed);
        let has_minimap = s
            .addons
            .get("Blizzard_Minimap")
            .is_some_and(|a| a.manifest.allowed);
        let lod = s
            .addons
            .iter()
            .find(|a| {
                a.manifest.on_demand
                    && a.manifest.allowed
                    && a.manifest.enabled
                    && !s.addons.is_loaded(&a.name)
            })
            .map(|a| a.name.clone());
        eprintln!(
            "{channel}: loaded={loaded} lua_errors={} elapsed_ms={} {result:?}",
            s.lua_errors.len(),
            start.elapsed().as_millis()
        );
        drop(s);
        if let Err(e) = result {
            failures.push(format!(
                "{channel}: {e}; {:?}",
                env.state.borrow().lua_errors
            ));
            continue;
        }
        let verify = || {
            env.exec("assert(UIParent and UIParent:GetObjectType()=='Frame' and A_Admin==nil)")?;
            if has_ui_parent {
                env.exec("assert(C_AddOns.IsAddOnLoaded('Blizzard_UIParent'))")?;
            }
            if has_minimap {
                env.exec("assert(C_AddOns.IsAddOnLoaded('Blizzard_Minimap') and Minimap and Minimap:GetObjectType()=='Minimap')")?;
            }
            let lod = lod.expect("snapshot contains a game LoD addon");
            env.exec(&format!(
                "assert(C_AddOns.LoadAddOn({lod:?})); assert(C_AddOns.IsAddOnLoaded({lod:?}))"
            ))
            .inspect(|_| eprintln!("{channel}: loaded LoD {lod}"))
        };
        if let Err(e) = verify() {
            failures.push(format!("{channel}: {e}"));
        }
        let s = env.state.borrow();
        if !s.lua_errors.is_empty() {
            failures.push(format!("{channel}: {:?}", s.lua_errors));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn run_addon(toc: &Path, slash: &str) -> WowLuaEnv {
    let mut env = open("retail", Some(toc));
    env.boot().unwrap();
    assert!(env.dispatch_slash(slash).unwrap());
    for _ in 0..4 {
        env.advance_us(ManualClock::DEFAULT_FRAME_STEP_US).unwrap();
    }
    env.exec("assert(A_Admin == nil)").unwrap();
    assert!(
        env.state.borrow().lua_errors.is_empty(),
        "{:?}",
        env.state.borrow().lua_errors
    );
    env
}

#[test]
#[ignore = "requires local WoW client and cached channel snapshots"]
fn phase3_rurutiasuite() {
    let path = Path::new(
        r"D:\Game\World of Warcraft\_retail_\Interface\AddOns\RurutiaSuite\RurutiaSuite_Mainline.toc",
    );
    assert!(path.is_file(), "RurutiaSuite is not installed");
    let mut env = run_addon(path, "/rs");
    env.exec(r#"assert(RurutiaSuite.addonName == 'RurutiaSuite')
        assert(RurutiaSuite.Bootstrap.initialized == true and RurutiaSuite.Launcher.initialized == true)
        assert(RurutiaSuiteMainWindow:IsShown())
        local mw = RurutiaSuite.UISystem and RurutiaSuite.UISystem.mainWindow
        assert(mw and mw.currentPage ~= nil, 'MainWindow right content pane failed to select a page')
        local vp = mw.contentViewport and mw.contentViewport.frame
        local page = vp and ({vp:GetChildren()})[1]
        assert(page and page:IsShown() and page:GetWidth() > 400 and page:GetHeight() > 300, 'MainWindow right content pane is blank or collapsed')
        local cr, cg, cb = ChatFrame1Background:GetVertexColor()
        assert(cr < 0.1 and cg < 0.1 and cb < 0.1 and ChatFrame1Background:GetAlpha() < 0.9, 'ChatFrame1Background stayed opaque white')
        assert(RSOptionsPanel and RurutiaSuite.OptionsPanel.registered == true)"#).unwrap();
    let scene = env.emit_scene_interned();
    let icon = scene
        .hit_regions
        .iter()
        .find(|r| r.name.as_deref() == Some("LibDBIcon10_RurutiaSuite"))
        .expect("RurutiaSuite minimap launcher");
    let rect = icon.rect;
    assert!(rect.width > 0. && rect.height > 0.);
    let x = rect.x + rect.width / 2.;
    let y = rect.y + rect.height / 2.;
    assert_eq!(env.hit_test(UiPoint { x, y }), Some(icon.frame_id));
    assert!(
        env.dispatch_input(&HostInputEvent::MouseMove { x, y })
            .unwrap()
    );
    assert!(
        env.dispatch_input(&HostInputEvent::MouseClick {
            x,
            y,
            button: MouseButton::Left
        })
        .unwrap()
    );
    assert!(env.state.borrow().lua_errors.is_empty());
    eprintln!(
        "RurutiaSuite /rs: launcher_rect=({}, {}, {}, {}) hover=true click=true options=true lua_errors=0",
        rect.x, rect.y, rect.width, rect.height
    );
}

#[test]
#[ignore = "requires local WoW client and cached channel snapshots"]
fn phase3_lychee_workbench() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../addon/Lychee Dev.toc");
    let mut env = run_addon(&path, "/dev");
    env.exec("assert(LycheeToolkitWindow:IsShown())").unwrap();
    eprintln!("Lychee Dev /dev: LycheeToolkitWindow shown, lua_errors=0");
}
