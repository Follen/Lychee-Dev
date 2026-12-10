use lychee_emulate::{HostInputEvent, WowLuaEnv};

#[path = "support/scene_env.rs"]
mod support;

fn edge(env: &mut WowLuaEnv, key: &str, modifiers: &[&str], down: bool) -> bool {
    let key = key.to_owned();
    let shift = modifiers.contains(&"SHIFT");
    let ctrl = modifiers.contains(&"CTRL");
    let alt = modifiers.contains(&"ALT");
    let event = if down {
        HostInputEvent::KeyDown {
            key,
            shift,
            ctrl,
            alt,
        }
    } else {
        HostInputEvent::KeyUp {
            key,
            shift,
            ctrl,
            alt,
        }
    };
    env.dispatch_input(&event).unwrap()
}

fn tap(env: &mut WowLuaEnv, key: &str, modifiers: &[&str]) {
    edge(env, key, modifiers, true);
    edge(env, key, modifiers, false);
}

#[test]
fn hidden_button_runs_the_three_click_scripts_on_the_selected_edge() {
    let mut env = support::env();
    env.exec(r#"
        clicks = {}
        MyBtn = CreateFrame("Button", "MyBtn", UIParent)
        MyBtn:Hide()
        MyBtn:RegisterForClicks("AnyDown", "RightButtonUp")
        for _, script in ipairs({"PreClick", "OnClick", "PostClick"}) do
            MyBtn:SetScript(script, function(self, button, down)
                table.insert(clicks, script .. ":" .. button .. ":" .. tostring(down))
            end)
        end
        assert(SetBindingClick("r", "MyBtn", "RightButton"))
        assert(SetBinding("F", "CLICK MyBtn:RightButton"))
        assert(SetBindingClick("G", "MyBtn"))
        assert(GetBindingAction("g") == "CLICK MyBtn:LeftButton")
        assert(SetBinding("H", "CLICK MyBtn"))
        assert(not SetBindingClick("", "MyBtn"))
        function checkClick(button, down)
            local suffix = ":" .. button .. ":" .. tostring(down)
            assert(table.concat(clicks, ",") == "PreClick" .. suffix .. ",OnClick" .. suffix .. ",PostClick" .. suffix)
            clicks = {}
        end
    "#).unwrap();
    for (key, setting, down) in [
        ("R", "1", true),
        ("F", "0", false),
        ("R", "false", false),
        ("F", "true", true),
    ] {
        env.exec(&format!("SetCVar('ActionButtonUseKeyDown', '{setting}')"))
            .unwrap();
        edge(&mut env, key, &[], true);
        if down {
            env.exec("checkClick('RightButton', true)").unwrap();
        } else {
            env.exec("assert(#clicks == 0)").unwrap();
        }
        edge(&mut env, key, &[], false);
        if down {
            env.exec("assert(#clicks == 0)").unwrap();
        } else {
            env.exec("checkClick('RightButton', false)").unwrap();
        }
    }
    for key in ["G", "H"] {
        tap(&mut env, key, &[]);
        env.exec("checkClick('LeftButton', true)").unwrap();
    }
    env.exec("MyBtn:RegisterForClicks('RightButtonUp')")
        .unwrap();
    tap(&mut env, "R", &[]);
    env.exec("SetCVar('ActionButtonUseKeyDown', '0')").unwrap();
    tap(&mut env, "G", &[]);
    env.exec("MyBtn:Disable()").unwrap();
    tap(&mut env, "R", &[]);
    env.exec("MyBtn:Enable(); MyBtn:SetForbidden()").unwrap();
    tap(&mut env, "R", &[]);
    env.exec("assert(#clicks == 0)").unwrap();
}

#[test]
fn overrides_prefer_priority_then_recency_and_clear_by_owner() {
    let mut env = support::env();
    env.exec(
        r#"
        hits = {}
        for _, name in ipairs({"Base", "High", "Low", "NewHigh"}) do
            local b = CreateFrame("Button", name, UIParent)
            b:RegisterForClicks("AnyDown")
            b:SetScript("OnClick", function(self) table.insert(hits, self:GetName()) end)
        end
        assert(SetBinding("shift-ctrl-q", "CLICK Base"))
        SetOverrideBindingClick(High, true, "ctrl-SHIFT-Q", "High")
        SetOverrideBinding(Low, false, "SHIFT-ctrl-Q", "CLICK Low")
        assert(GetBindingAction("Ctrl-Shift-Q") == "CLICK Base")
        assert(GetBindingAction("Shift-Ctrl-Q", true) == "CLICK High:LeftButton")
    "#,
    )
    .unwrap();
    let mods = &["CTRL", "SHIFT"];
    tap(&mut env, "q", mods);
    env.exec("SetOverrideBindingClick(NewHigh, true, 'SHIFT-CTRL-Q', 'NewHigh')")
        .unwrap();
    tap(&mut env, "Q", mods);
    env.exec("ClearOverrideBindings(NewHigh)").unwrap();
    tap(&mut env, "Q", mods);
    env.exec("ClearOverrideBindings(High)").unwrap();
    tap(&mut env, "Q", mods);
    env.exec("ClearOverrideBindings(Low)").unwrap();
    tap(&mut env, "Q", mods);
    env.exec("assert(table.concat(hits, ',') == 'High,NewHigh,High,Low,Base')")
        .unwrap();
}

#[test]
fn modifier_chords_do_not_dispatch_the_bare_key() {
    let mut env = support::env();
    env.exec(r#"
        hits = {}
        for index, key in ipairs({"1", "Q", "2", "SHIFT-1", "SHIFT-CTRL-Q", "ALT-2", "SHIFT-ALT-CTRL--"}) do
            local name = "ChordButton" .. index
            local b = CreateFrame("Button", name, UIParent)
            b:RegisterForClicks("LeftButtonDown")
            b:SetScript("OnClick", function() table.insert(hits, key) end)
            assert(SetBindingClick(key, name))
        end
        assert(GetBindingAction("ctrl-shift-q") == GetBindingAction("shift-ctrl-Q"))
        assert(GetBindingKey(GetBindingAction("shift-alt-ctrl--")) == "ALT-CTRL-SHIFT--")
    "#).unwrap();
    tap(&mut env, "1", &["SHIFT"]);
    tap(&mut env, "q", &["SHIFT", "CTRL"]);
    tap(&mut env, "2", &["ALT"]);
    tap(&mut env, "-", &["ALT", "CTRL", "SHIFT"]);
    tap(&mut env, "1", &["CTRL"]);
    tap(&mut env, "Q", &[]);
    env.exec("assert(table.concat(hits, ',') == 'SHIFT-1,SHIFT-CTRL-Q,ALT-2,SHIFT-ALT-CTRL--,Q')")
        .unwrap();
}

#[test]
fn action_bindings_resolve_main_bonus_and_multi_bar_buttons() {
    let mut env = support::env();
    env.exec(r#"
        hits = {}
        for _, name in ipairs({"ActionButton1", "ActionButton12", "MultiBarBottomLeftButton2",
                "MultiBarBottomRightButton3", "MultiBarRightButton4", "MultiBarLeftButton5", "ActionButton13"}) do
            local b = CreateFrame("Button", name, UIParent)
            b:RegisterForClicks("LeftButtonDown")
            b:SetScript("OnClick", function(self, button, down)
                table.insert(hits, self:GetName() .. ":" .. button .. ":" .. tostring(down))
            end)
        end
    "#).unwrap();
    tap(&mut env, "1", &[]);
    env.exec("assert(hits[1] == 'ActionButton1:LeftButton:true' and #hits == 1)")
        .unwrap();
    for (action, name) in [
        ("BONUSACTIONBUTTON12", "ActionButton12"),
        ("MULTIACTIONBAR1BUTTON2", "MultiBarBottomLeftButton2"),
        ("MULTIACTIONBAR2BUTTON3", "MultiBarBottomRightButton3"),
        ("MULTIACTIONBAR3BUTTON4", "MultiBarRightButton4"),
        ("MULTIACTIONBAR4BUTTON5", "MultiBarLeftButton5"),
    ] {
        env.exec(&format!("hits = {{}}; assert(SetBinding('F', '{action}'))"))
            .unwrap();
        tap(&mut env, "F", &[]);
        env.exec(&format!(
            "assert(hits[1] == '{name}:LeftButton:true' and #hits == 1)"
        ))
        .unwrap();
    }
    env.exec("hits = {}; SetBinding('F', 'ACTIONBUTTON13')")
        .unwrap();
    tap(&mut env, "F", &[]);
    env.exec("assert(#hits == 0)").unwrap();
}

#[test]
fn editbox_and_keyboard_frames_get_first_chance_on_both_edges() {
    let mut env = support::env();
    env.exec(
        r#"
        clicks, keys = 0, {}
        local button = CreateFrame("Button", "ActionButton1", UIParent)
        button:RegisterForClicks("AnyDown", "AnyUp")
        button:SetScript("OnClick", function() clicks = clicks + 1 end)
        SetBindingClick("F", "ActionButton1")
        box = CreateFrame("EditBox", nil, UIParent)
        box:SetScript("OnKeyDown", function(_, k) table.insert(keys, k .. "Down") end)
        box:SetScript("OnKeyUp", function(_, k) table.insert(keys, k .. "Up") end)
        box:SetFocus()
    "#,
    )
    .unwrap();
    tap(&mut env, "1", &[]);
    env.exec("SetCVar('ActionButtonUseKeyDown', '0')").unwrap();
    tap(&mut env, "F", &[]);
    env.exec(
        r#"
        assert(clicks == 0 and table.concat(keys, ",") == "1Down,1Up,FDown,FUp")
        box:ClearFocus()
        capture = CreateFrame("Frame", nil, UIParent)
        capture:EnableKeyboard(true)
        capture:SetPropagateKeyboardInput(false)
    "#,
    )
    .unwrap();
    tap(&mut env, "1", &[]);
    env.exec("assert(clicks == 0); capture:SetPropagateKeyboardInput(true)")
        .unwrap();
    tap(&mut env, "1", &[]);
    env.exec("assert(clicks == 1); capture:SetPropagateKeyboardInput(false); capture:Hide()")
        .unwrap();
    tap(&mut env, "F", &[]);
    env.exec("assert(clicks == 2)").unwrap();
    env.exec(
        r#"
        capture:Show()
        capture:SetPropagateKeyboardInput(true)
        capture:SetScript("OnKeyUp", function() box:SetFocus() end)
    "#,
    )
    .unwrap();
    tap(&mut env, "F", &[]);
    env.exec("assert(box:HasFocus() and clicks == 2)").unwrap();
}

#[test]
fn escape_and_chat_follow_the_binding_and_keep_the_slash_fallback() {
    let mut env = support::env();
    env.exec(
        r#"
        menu, chat = 0, {}
        function ToggleGameMenu() menu = menu + 1 end
        function ChatFrame_OpenChat(prefix) table.insert(chat, prefix) end
        UISpecialFrames = {"BindingPopup"}
        CreateFrame("Frame", "BindingPopup", UIParent):Show()
    "#,
    )
    .unwrap();
    tap(&mut env, "ESCAPE", &[]);
    env.exec("assert(not BindingPopup:IsShown() and menu == 0)")
        .unwrap();
    tap(&mut env, "ESCAPE", &[]);
    env.exec("assert(menu == 1); assert(SetBinding('ESCAPE')); assert(SetBinding('F10', 'TOGGLEGAMEMENU'))").unwrap();
    assert!(!edge(&mut env, "ESCAPE", &[], true));
    tap(&mut env, "F10", &[]);
    tap(&mut env, "RETURN", &[]);
    tap(&mut env, "/", &[]);
    env.exec(
        r#"
        assert(menu == 2 and #chat == 2 and chat[1] == "" and chat[2] == "")
        ChatFrameUtil = { OpenChat = ChatFrame_OpenChat }
        ChatFrame_OpenChat = nil
        assert(SetBinding("/", "OPENCHATSLASH"))
        assert(SetBinding("return"))
        assert(GetBindingAction("ENTER") == "")
    "#,
    )
    .unwrap();
    tap(&mut env, "/", &[]);
    tap(&mut env, "/", &["CTRL"]);
    tap(&mut env, "ENTER", &[]);
    env.exec("assert(#chat == 3 and chat[3] == '/')").unwrap();
}

#[test]
fn toggle_commands_call_present_ui_functions_on_keydown() {
    let mut env = support::env();
    for (action, function) in [
        ("TOGGLEBACKPACK", "ToggleBackpack"),
        ("OPENALLBAGS", "ToggleAllBags"),
        ("TOGGLECHARACTER0", "ToggleCharacter"),
        ("TOGGLESPELLBOOK", "ToggleSpellBook"),
        ("TOGGLETALENTS", "ToggleTalentFrame"),
        ("TOGGLEWORLDMAP", "ToggleWorldMap"),
        ("TOGGLEQUESTLOG", "ToggleQuestLog"),
    ] {
        env.exec(&format!(
            r#"
            args = nil
            function {function}(...) args = {{ count = select('#', ...), ... }} end
            assert(SetBinding("F", "{action}"))
        "#
        ))
        .unwrap();
        assert!(edge(&mut env, "F", &[], true), "{action}");
        if action == "TOGGLECHARACTER0" {
            env.exec("assert(args.count == 1 and args[1] == 'PaperDollFrame')")
                .unwrap();
        } else {
            env.exec("assert(args.count == 0)").unwrap();
        }
        env.exec("args = nil").unwrap();
        assert!(!edge(&mut env, "F", &[], false), "{action}");
        env.exec(&format!("assert(args == nil); {function} = nil"))
            .unwrap();
        assert!(!edge(&mut env, "F", &[], true), "{action}");
    }
}
