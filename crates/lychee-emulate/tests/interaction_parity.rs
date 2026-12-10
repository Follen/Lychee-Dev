use lychee_emulate::{
    CursorShape, HostInputEvent, MouseButton, WowLuaEnv, input_dispatch::desired_cursor,
};

#[path = "support/scene_env.rs"]
mod support;

fn move_to(env: &mut WowLuaEnv, x: f32, y: f32) {
    env.dispatch_input(&HostInputEvent::MouseMove { x, y })
        .unwrap();
}
fn press(env: &mut WowLuaEnv, x: f32, y: f32) {
    env.dispatch_input(&HostInputEvent::MouseDown {
        button: MouseButton::Left,
        x,
        y,
    })
    .unwrap();
}
fn release(env: &mut WowLuaEnv, x: f32, y: f32) {
    env.dispatch_input(&HostInputEvent::MouseUp {
        button: MouseButton::Left,
        x,
        y,
    })
    .unwrap();
}
fn cursor(env: &WowLuaEnv) -> CursorShape {
    desired_cursor(&env.state.borrow())
}

#[test]
fn scaled_top_left_resize_clamps_keeps_opposite_edges_and_notifies_once() {
    let mut env = support::env();
    env.exec(
        r#"
        f = CreateFrame("Frame", nil, UIParent)
        f:SetScale(2)
        f:SetSize(40, 30)
        f:SetPoint("TOPLEFT", 10, -10)
        f:SetResizable(true)
        f:SetResizeBounds(30, 20, 50, 35)
        f:EnableMouse(true)
        f:SetScript("OnMouseDown", function(self) self:StartSizing("TOPLEFT") end)
        f:SetScript("OnMouseUp", function(self)
            up = true
            self:StopMovingOrSizing()
        end)
    "#,
    )
    .unwrap();
    env.advance_us(0).unwrap();
    env.exec(
        r#"
        right, bottom = f:GetRight(), f:GetBottom()
        calls = 0
        f:SetScript("OnSizeChanged", function(self, w, h)
            calls = calls + 1
            assert(w == self:GetWidth() and h == self:GetHeight())
            assert(self:GetRight() == right and self:GetBottom() == bottom)
        end)
    "#,
    )
    .unwrap();
    press(&mut env, 22., 22.);
    assert_eq!(cursor(&env), CursorShape::SizeNwSe);
    move_to(&mut env, 12., 18.);
    env.exec("assert(f:GetWidth() == 45 and f:GetHeight() == 32 and calls == 1)")
        .unwrap();
    move_to(&mut env, -20., -20.);
    move_to(&mut env, -12., -12.);
    env.exec("assert(f:GetWidth() == 50 and f:GetHeight() == 35 and calls == 2)")
        .unwrap();
    move_to(&mut env, 60., 64.);
    release(&mut env, 60., 64.);
    move_to(&mut env, 1., 1.);
    env.advance_us(1).unwrap();
    env.exec("assert(up and f:IsUserPlaced() and f:GetWidth() == 30 and f:GetHeight() == 20 and calls == 3)").unwrap();
    assert_eq!(cursor(&env), CursorShape::Arrow);
}

#[test]
fn sizing_releases_capture_on_mouse_up_and_blur_without_a_stop_script() {
    let mut env = support::env();
    env.exec(
        r#"
        f = CreateFrame("Frame", nil, UIParent)
        f:SetSize(40, 30)
        f:SetPoint("TOPLEFT")
        f:SetResizable(true)
        f:EnableMouse(true)
        f:SetScript("OnMouseDown", function(self) self:StartSizing() end)
        f:SetScript("OnMouseUp", function(self) upBeforeStop = not self:IsUserPlaced() end)
    "#,
    )
    .unwrap();
    press(&mut env, 10., 10.);
    move_to(&mut env, 13., 14.);
    release(&mut env, 13., 14.);
    env.exec("assert(upBeforeStop and f:GetWidth() == 43 and f:GetHeight() == 34)")
        .unwrap();
    assert_eq!(cursor(&env), CursorShape::Arrow);
    press(&mut env, 10., 10.);
    move_to(&mut env, -80., -80.);
    env.dispatch_input(&HostInputEvent::FocusLost).unwrap();
    assert_eq!(cursor(&env), CursorShape::Arrow);
    move_to(&mut env, 80., 80.);
    env.exec("assert(f:GetWidth() == 1 and f:GetHeight() == 1)")
        .unwrap();
}

#[test]
fn drag_grip_resizes_an_opposing_anchor_and_releases_before_drag_stop() {
    let mut env = support::env();
    env.exec(
        r#"
        owner = CreateFrame("Frame", nil, UIParent)
        owner:SetPoint("TOPLEFT", UIParent, "TOPLEFT", 20, -20)
        owner:SetPoint("BOTTOMRIGHT", UIParent, "TOPLEFT", 100, -80)
        owner:SetResizable(true)
        grip = CreateFrame("Button", nil, owner)
        grip:SetPoint("BOTTOMRIGHT")
        grip:SetSize(12, 12)
        grip:RegisterForDrag("LeftButton")
        order = ""
        grip:SetScript("OnDragStart", function() owner:StartSizing("RIGHT") end)
        grip:SetScript("OnMouseUp", function()
            assert(owner:IsDragging())
            order = order .. "up"
        end)
        grip:SetScript("OnDragStop", function()
            order = order .. "stop"
            owner:StopMovingOrSizing()
        end)
    "#,
    )
    .unwrap();
    press(&mut env, 94., 74.);
    move_to(&mut env, 104., 84.);
    assert_eq!(cursor(&env), CursorShape::SizeWe);
    env.exec(
        "assert(owner:GetLeft() == 20 and owner:GetWidth() == 90 and owner:GetHeight() == 60)",
    )
    .unwrap();
    release(&mut env, 104., 84.);
    env.exec("assert(order == 'upstop' and not owner:IsDragging())")
        .unwrap();
}

#[test]
fn color_wheel_and_value_bar_capture_update_rgb_and_release() {
    let mut env = support::env();
    env.exec(
        r#"
        f = CreateFrame("ColorSelect", nil, UIParent)
        f:SetPoint("TOPLEFT")
        f:SetSize(120, 100)
        f:EnableMouse(true)
        f:SetColorAlpha(0.25)
        calls = 0
        f:SetScript("OnColorSelect", function(self, r, g, b)
            local rr, gg, bb = self:GetColorRGB()
            assert(r == rr and g == gg and b == bb)
            calls = calls + 1
        end)
        function check(h, s, v, r, g, b, n)
            local hue, sat, value = f:GetColorHSV()
            local rr, gg, bb = f:GetColorRGB()
            local function near(a, b) return math.abs(a-b) < 0.0001 end
            assert(near(hue, h) and near(sat, s) and near(value, v))
            assert(near(rr, r) and near(gg, g) and near(bb, b))
            assert(f:GetColorAlpha() == 0.25 and calls == n)
        end
    "#,
    )
    .unwrap();
    press(&mut env, 75., 50.);
    env.exec("check(0, 0.5, 1, 1, 0.5, 0.5, 1)").unwrap();
    move_to(&mut env, 50., -10.);
    release(&mut env, 50., -10.);
    move_to(&mut env, 0., 50.);
    env.exec("check(90, 1, 1, 0.5, 1, 0, 2)").unwrap();
    press(&mut env, 112., 25.);
    env.exec("check(90, 1, 0.75, 0.375, 0.75, 0, 3)").unwrap();
    move_to(&mut env, 10., 120.);
    env.dispatch_input(&HostInputEvent::FocusLost).unwrap();
    move_to(&mut env, 112., 0.);
    env.exec("check(90, 1, 0, 0, 0, 0, 4)").unwrap();
    press(&mut env, 25., 50.);
    move_to(&mut env, 25., 50.);
    release(&mut env, 25., 50.);
    env.exec("check(180, 0.5, 0, 0, 0, 0, 5)").unwrap();
}

#[test]
fn hyperlink_hover_reports_changes_within_a_frame_and_on_focus_loss() {
    let mut env = support::env();
    env.exec(r#"
        html = CreateFrame("SimpleHTML", nil, UIParent)
        html:SetPoint("TOPLEFT")
        html:SetSize(180, 60)
        html:SetJustifyH("LEFT")
        html:SetText('<html><body><p><a href="quest:1">One</a></p><p><a href="item:2">Two</a></p></body></html>')
        log = {}
        for _, name in ipairs({"OnHyperlinkEnter", "OnHyperlinkLeave"}) do
            html:SetScript(name, function(self, target, label)
                assert(self == html)
                table.insert(log, name .. " " .. target .. " " .. label)
            end)
        end
    "#).unwrap();
    move_to(&mut env, 1., 2.);
    move_to(&mut env, 3., 3.);
    assert_eq!(cursor(&env), CursorShape::Hand);
    move_to(&mut env, 2., 19.);
    move_to(&mut env, 150., 19.);
    assert_eq!(cursor(&env), CursorShape::Arrow);
    move_to(&mut env, 1., 2.);
    env.dispatch_input(&HostInputEvent::FocusLost).unwrap();
    assert_eq!(cursor(&env), CursorShape::Arrow);
    env.exec(
        r#"
        assert(table.concat(log, ",") == table.concat({
            "OnHyperlinkEnter quest:1 One", "OnHyperlinkLeave quest:1 One",
            "OnHyperlinkEnter item:2 Two", "OnHyperlinkLeave item:2 Two",
            "OnHyperlinkEnter quest:1 One", "OnHyperlinkLeave quest:1 One"
        }, ","), table.concat(log, ","))
    "#,
    )
    .unwrap();
}

#[test]
fn message_and_fontstring_links_share_pointer_enter_and_leave() {
    let mut env = support::env();
    env.exec(
        r#"
        local chat = CreateFrame("MessageFrame", nil, UIParent)
        chat:SetPoint("TOPLEFT")
        chat:SetSize(100, 16)
        chat:SetJustifyH("LEFT")
        chat:EnableMouse(true)
        chat:AddMessage("|Hitem:3|hThree|h", 1, 1, 1)
        local label = UIParent:CreateFontString(nil, "ARTWORK")
        label:SetPoint("TOPLEFT", 0, -32)
        label:SetSize(100, 16)
        label:SetJustifyH("LEFT")
        label:SetJustifyV("TOP")
        label:SetText("|Hspell:4|hFour|h")
        UIParent.EnableMouseMotion(label, true)
        seen = {}
        for _, f in ipairs({chat, label}) do
            f:SetScript("OnHyperlinkEnter", function(_, target, text)
                table.insert(seen, "+" .. target .. " " .. text)
            end)
            f:SetScript("OnHyperlinkLeave", function(_, target, text)
                table.insert(seen, "-" .. target .. " " .. text)
            end)
        end
    "#,
    )
    .unwrap();
    move_to(&mut env, 2., 8.);
    assert_eq!(cursor(&env), CursorShape::Hand);
    move_to(&mut env, 2., 35.);
    assert_eq!(cursor(&env), CursorShape::Hand);
    move_to(&mut env, 185., 120.);
    env.exec("assert(table.concat(seen, ',') == '+item:3 Three,-item:3 Three,+spell:4 Four,-spell:4 Four', table.concat(seen, ','))").unwrap();
}

#[test]
fn horizontal_wheel_scrolls_within_bounds_and_yields_to_lua_handlers() {
    let mut env = support::env();
    env.exec(
        r#"
        sf = CreateFrame("ScrollFrame", nil, UIParent)
        sf:SetPoint("TOPLEFT")
        sf:SetSize(30, 40)
        child = CreateFrame("Frame", nil, sf)
        child:SetPoint("TOPLEFT")
        child:SetSize(50, 100)
        sf:SetScrollChild(child)
        sf:EnableMouseWheel(true)
    "#,
    )
    .unwrap();
    let wheel = |delta| HostInputEvent::MouseWheelHorizontal {
        delta,
        x: 10.,
        y: 10.,
    };
    env.dispatch_input(&wheel(2.5)).unwrap();
    env.exec("assert(sf:GetHorizontalScroll() == 2.5 and sf:GetVerticalScroll() == 0)")
        .unwrap();
    env.dispatch_input(&wheel(100.)).unwrap();
    env.exec("assert(sf:GetHorizontalScroll() == sf:GetHorizontalScrollRange() and sf:GetHorizontalScroll() == 20)").unwrap();
    env.dispatch_input(&wheel(-100.)).unwrap();
    env.exec(
        r#"
        assert(sf:GetHorizontalScroll() == 0)
        sf:HookScript("OnMouseWheel", function(_, delta) received = delta end)
    "#,
    )
    .unwrap();
    env.dispatch_input(&wheel(0.5)).unwrap();
    env.exec("assert(received == 0.5 and sf:GetHorizontalScroll() == 0)")
        .unwrap();
    let vertical =
        serde_json::from_str(r#"{"kind":"mouse_wheel","x":10,"y":10,"delta":-1}"#).unwrap();
    env.dispatch_input(&vertical).unwrap();
    env.exec("assert(received == -1 and sf:GetHorizontalScroll() == 0)")
        .unwrap();
}

#[test]
fn cursor_uses_the_drag_anchor_then_hover_then_lua_override() {
    let mut env = support::env();
    assert_eq!(cursor(&env), CursorShape::Arrow);
    env.exec(
        r#"
        box = CreateFrame("EditBox", nil, UIParent)
        box:SetPoint("TOPLEFT")
        box:SetSize(100, 40)
        box:SetMovable(true)
        box:SetResizable(true)
        assert(SetCursor("text"))
    "#,
    )
    .unwrap();
    assert_eq!(cursor(&env), CursorShape::IBeam);
    env.exec("assert(SetCursor('Interface/CustomCursor'))")
        .unwrap();
    assert_eq!(cursor(&env), CursorShape::Hand);
    move_to(&mut env, 5., 5.);
    assert_eq!(cursor(&env), CursorShape::IBeam);
    for (anchor, expected) in [
        ("TOPLEFT", CursorShape::SizeNwSe),
        ("TOP", CursorShape::SizeNs),
        ("TOPRIGHT", CursorShape::SizeNeSw),
        ("RIGHT", CursorShape::SizeWe),
        ("BOTTOMRIGHT", CursorShape::SizeNwSe),
        ("BOTTOM", CursorShape::SizeNs),
        ("BOTTOMLEFT", CursorShape::SizeNeSw),
        ("LEFT", CursorShape::SizeWe),
    ] {
        env.exec(&format!("box:StartSizing('{anchor}')")).unwrap();
        assert_eq!(cursor(&env), expected, "{anchor}");
        env.exec("box:StopMovingOrSizing()").unwrap();
    }
    env.exec("box:StartMoving()").unwrap();
    assert_eq!(cursor(&env), CursorShape::SizeAll);
    env.exec("box:StopMovingOrSizing(); assert(SetCursor(nil))")
        .unwrap();
    move_to(&mut env, 180., 110.);
    assert_eq!(cursor(&env), CursorShape::Arrow);
}
