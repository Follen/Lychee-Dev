use std::{fs, path::Path};

use lychee_emulate::{
    AlignmentLevel, RuntimeProfile, SourceFamily,
    event::{self, Event, EventArg, EventQueue, ScriptHandler, ScriptRegistry},
    widget::{AnchorPoint, BlendMode, Frame, WidgetRegistry, WidgetType},
    xml::{self, AnimationXml, FrameXml, XmlElement, XmlTemplateStore},
};
use lychee_lua_vm::{Lua, LuaApiMut, LuaResult};

fn frame_xml(source: &str) -> FrameXml {
    let ui = xml::parse_xml(source).unwrap();
    let XmlElement::Frame(frame) = ui.elements.into_iter().next().unwrap() else {
        panic!("fixture must declare a Frame");
    };
    frame
}

#[test]
fn same_thread_reload_keeps_templates_and_cached_chains_in_their_own_vm() -> LuaResult<()> {
    let mut live_vm = Lua::new()?;
    let mut reload_vm = Lua::new()?;
    live_vm.state_mut().set_app_data(XmlTemplateStore::new());
    reload_vm.state_mut().set_app_data(XmlTemplateStore::new());
    let live = live_vm
        .state_mut()
        .app_data_mut::<XmlTemplateStore>()
        .unwrap();
    let reload = reload_vm
        .state_mut()
        .app_data_mut::<XmlTemplateStore>()
        .unwrap();

    let base = frame_xml(
        r#"<Ui><Frame><Size x="40"/><Scripts><OnLoad>x=1</OnLoad></Scripts></Frame></Ui>"#,
    );
    let child = frame_xml(r#"<Ui><Frame inherits="Base"><Size y="10"/></Frame></Ui>"#);
    live.register_frame_template("Base", "Frame", base);
    live.register_frame_template("Child", "Button", child.clone());
    live.register_texture_template("Icon", Default::default());
    live.register_font_string_template("Label", Default::default());
    live.register_anim_group_template("Group", Default::default());
    live.register_animation_template(
        "Pulse",
        AnimationXml {
            duration: Some(1.0),
            ..Default::default()
        },
    );
    reload.register_frame_template("Child", "Slider", child);
    assert!(reload.get_template("Base").is_none());
    assert!(reload.get_texture_template("Icon").is_none());
    assert!(reload.get_font_string_template("Label").is_none());
    assert!(reload.get_anim_group_template("Group").is_none());
    assert!(reload.resolve_animation_templates("Pulse").is_err());

    let chain = live.get_template_chain("Child");
    assert_eq!(
        chain
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        ["Base", "Child"]
    );
    assert_eq!(live.get_template_lifecycle_flags("Child"), (true, false));
    assert_eq!(reload.get_template_chain("Child").len(), 1);
    assert_eq!(reload.get_template_lifecycle_flags("Child"), (false, false));

    reload.register_frame_template(
        "Base",
        "Frame",
        frame_xml(
            r#"<Ui><Frame><Size x="75"/><Scripts><OnShow>x=2</OnShow></Scripts></Frame></Ui>"#,
        ),
    );
    assert_eq!(reload.get_template_chain("Child").len(), 2);
    assert_eq!(reload.get_template_lifecycle_flags("Child"), (false, true));
    assert_eq!(reload.get_template_info("Child").unwrap().width, 75.0);
    assert_eq!(live.get_template_info("Child").unwrap().width, 40.0);
    assert_eq!(live.get_template("child").unwrap().widget_type, "Button");

    reload.register_texture_template("Icon", Default::default());
    reload.register_font_string_template("Label", Default::default());
    reload.register_anim_group_template("Group", Default::default());
    reload.register_animation_template("Pulse", Default::default());
    reload.clear();
    assert!(reload.get_template_chain("Child").is_empty());
    assert_eq!(reload.get_template_lifecycle_flags("Child"), (false, false));
    assert!(reload.get_texture_template("Icon").is_none());
    assert!(reload.get_font_string_template("Label").is_none());
    assert!(reload.get_anim_group_template("Group").is_none());
    assert!(reload.get_animation_template("Pulse").is_none());
    assert_eq!(live.get_template_chain("Child").len(), 2);
    assert_eq!(live.get_template_lifecycle_flags("Child"), (true, false));
    assert!(live.get_texture_template("Icon").is_some());
    assert!(live.get_font_string_template("Label").is_some());
    assert!(live.get_anim_group_template("Group").is_some());
    assert_eq!(
        live.resolve_animation_templates("Pulse").unwrap()[0].duration,
        Some(1.0)
    );
    Ok(())
}

fn profile(channel: &str, interface: u32) -> RuntimeProfile {
    RuntimeProfile::from_channel_alias(
        channel,
        "",
        0,
        interface,
        "enUS",
        AlignmentLevel::InterfaceOnly,
    )
    .unwrap()
}

#[test]
fn test_build_addons_stay_out_of_live_boot() {
    use lychee_emulate::toc::Manifest;
    let toc = b"## OnlyBetaAndPTR: 1\nEvents.lua";
    assert!(!Manifest::parse(toc, &profile("retail", 120107)).allowed);
    for channel in ["ptr", "beta"] {
        assert!(Manifest::parse(toc, &profile(channel, 120107)).allowed);
    }
}

#[test]
fn profiles_select_native_templates_aura_tags_and_event_rules_at_runtime() {
    let mists = profile("classic", 50500);
    let mut classic = XmlTemplateStore::for_family(mists.source_family);
    let mut retail = XmlTemplateStore::new();
    classic.register_intrinsic_templates();
    retail.register_intrinsic_templates();
    assert!(classic.get_template("ItemButtonTemplate").is_some());
    assert!(retail.get_template("ItemButtonTemplate").is_none());

    let current = profile("retail", 120105);
    let earlier = profile("retail", 120005);
    assert!(xml::widget_type_for_profile("AuraButton", &current).is_some());
    assert!(xml::widget_type_for_profile("AuraButton", &earlier).is_none());
    assert!(event::is_registerable_event(
        "UNKNOWN_CLASSIC_EVENT",
        &mists
    ));
    assert!(!event::is_registerable_event(
        "UNKNOWN_CLASSIC_EVENT",
        &current
    ));
    assert!(event::is_registerable_event(
        "UNIT_PING_PIN_ADDED",
        &current
    ));
    assert!(!event::is_registerable_event(
        "UNIT_PING_PIN_ADDED",
        &earlier
    ));
}

#[test]
fn deterministic_widget_identity_parenting_and_anchor_indexes() {
    let mut first = WidgetRegistry::new();
    let mut second = WidgetRegistry::for_profile(&profile("classic", 50500));
    for registry in [&mut first, &mut second] {
        assert_eq!(
            registry.register(Frame::new(WidgetType::Frame, Some("Root".into()), None)),
            1
        );
        assert_eq!(registry.next_region_order(), 2);
        assert_eq!(
            registry.register(Frame::new(
                WidgetType::Button,
                Some("Child".into()),
                Some(1)
            )),
            2
        );
        assert_eq!(registry.get(2).unwrap().region_order, 3);
        assert_eq!(registry.get(1).unwrap().children, [2]);
        let mut region = Frame::new(WidgetType::Texture, None, Some(1));
        region.set_point_with_name(
            AnchorPoint::Center,
            Some("Root".into()),
            AnchorPoint::Center,
            0.0,
            0.0,
        );
        let id = registry.register(region);
        assert_eq!(id, 3);
        assert_eq!(registry.iter_ids().collect::<Vec<_>>(), [1, 2, 3]);
        assert!(registry.get_anchor_dependents(1).unwrap().contains(&id));
    }

    for registry in [&mut first, &mut second] {
        registry.add_child(2, 3);
        registry.add_child(2, 3);
        assert_eq!(registry.get(1).unwrap().children, [2]);
        assert_eq!(registry.get(2).unwrap().children, [3]);
        assert_eq!(registry.get(3).unwrap().parent_id, Some(2));
        let region = registry.get_mut_for_anchor_edit(3).unwrap();
        region.set_point(AnchorPoint::Center, Some(2), AnchorPoint::Center, 0.0, 0.0);
        registry.mark_anchor_rect_dirty(3);
        assert!(registry.get_anchor_dependents(1).is_none());
        assert!(registry.get_anchor_dependents(2).unwrap().contains(&3));
        assert!(registry.would_create_anchor_cycle(2, 3));
    }
    first.get_mut_for_anchor_edit(3).unwrap().clear_all_points();
    first.mark_anchor_rect_dirty(3);
    assert!(first.get_anchor_dependents(2).is_none());
    assert!(second.get_anchor_dependents(2).unwrap().contains(&3));
    assert_eq!(first.next_region_order(), 5);
    assert_eq!(second.next_region_order(), 5);
}

#[test]
fn six_blend_tokens_round_trip_to_distinct_modes() {
    for (token, expected) in [
        ("DISABLE", BlendMode::Opaque),
        ("BLEND", BlendMode::Alpha),
        ("ALPHAKEY", BlendMode::AlphaKey),
        ("ADD", BlendMode::Additive),
        ("MOD", BlendMode::Modulate),
        ("MOD2X", BlendMode::Mod2x),
    ] {
        assert_eq!(BlendMode::from_token(token), expected);
        assert_eq!(BlendMode::from_token(&token.to_ascii_lowercase()), expected);
    }
}

#[test]
fn ime_composition_preserves_committed_utf8_and_reports_the_visible_cursor() {
    let mut frame = Frame::new(WidgetType::EditBox, None, None);
    frame.text = Some("A界Z".into());
    frame.editbox_cursor_pos = 2;
    let presentation = frame.editbox_presentation_mut();
    presentation.preedit_text = "🦀好".into();
    presentation.preedit_cursor = 1;
    assert_eq!(
        frame.editbox_display(SourceFamily::Mainline),
        (Some("A界🦀好Z".into()), 3)
    );
    assert_eq!(frame.text.as_deref(), Some("A界Z"));
    frame.editbox_password = true;
    assert_eq!(
        frame.editbox_display(SourceFamily::WrathTitan),
        (Some("*".repeat(12)), 8)
    );
}

#[test]
fn dispatch_preserves_listener_order_and_rechecks_the_current_unit_filter() {
    let mut widgets = WidgetRegistry::new();
    let mut scripts = ScriptRegistry::new();
    let all = widgets.register(Frame::default());
    let unit = widgets.register(Frame::default());
    scripts.set(all, ScriptHandler::OnEvent, 10);
    scripts.set(unit, ScriptHandler::OnEvent, 20);
    widgets.register_all_event_listener(all);
    widgets.register_unit_event_listener(unit, "UNIT_HEALTH", vec!["player".into()]);
    let mut queue = EventQueue::new();
    queue.push(Event {
        name: "UNIT_HEALTH".into(),
        args: vec![EventArg::String("target".into())],
    });
    let event = queue.drain().pop().unwrap();
    assert_eq!(event.listeners(&widgets), [unit, all]);
    assert_eq!(event.handler_for(unit, &widgets, &scripts), None);
    assert_eq!(event.handler_for(all, &widgets, &scripts), Some(10));
    widgets.register_unit_event_listener(unit, "UNIT_HEALTH", vec!["target".into()]);
    assert_eq!(event.handler_for(unit, &widgets, &scripts), Some(20));
    widgets.unregister_event_listener(unit, "UNIT_HEALTH");
    assert_eq!(event.handler_for(unit, &widgets, &scripts), None);
}

#[test]
fn bridge_registration_macros_install_callable_functions() -> LuaResult<()> {
    let mut lua = Lua::new()?;
    let state = lua.state_mut();
    let globals = state.global;
    lychee_emulate::define_functions!(state, globals, {
        "LookupId" => |id: i32| { Ok(id + 1) },
        "DefaultId" => || { Ok(1_i32) },
    })?;
    lua.exec("assert(LookupId(DefaultId()) == 2)")
}

#[test]
fn foundation_has_no_thread_registries_or_client_build_switches() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut dirs = vec![root.clone()];
    let tls = regex::Regex::new(r"thread_local\s*!").unwrap();
    let client = regex::Regex::new(r#"feature\s*=\s*"client-"#).unwrap();
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                let source = fs::read_to_string(&path).unwrap();
                assert!(!source.contains("catch_unwind"), "{}", path.display());
                assert!(!client.is_match(&source), "{}", path.display());
                if ["xml", "widget", "bridge", "event"]
                    .iter()
                    .any(|dir| path.starts_with(root.join(dir)))
                {
                    assert!(!tls.is_match(&source), "{}", path.display());
                }
            }
        }
    }
}
