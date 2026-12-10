use lychee_emulate::{UiVertex, WowLuaEnv, vertex_flags};

#[path = "support/scene_env.rs"]
mod support;

const TEXTURE: &str = "
    target = UIParent:CreateTexture('AnimatedTarget')
    target:SetPoint('CENTER')
    target:SetSize(24, 12)
    target:SetTexture('image')
";

const LINE: &str = "
    target = UIParent:CreateLine('AnimatedTarget')
    target:SetStartPoint('CENTER', UIParent, -20, 8)
    target:SetEndPoint('CENTER', UIParent, 20, 8)
    target:SetThickness(4)
    target:SetTexture('image')
";

fn vertices(env: &WowLuaEnv) -> Vec<UiVertex> {
    env.emit_scene(&mut |_| Some(1))
        .strata_batches
        .into_iter()
        .flat_map(|s| s.vertices)
        .collect()
}

fn parity(kind: &str, target: &str, setup: &str, configure: &str, midpoint: &str, baseline: &str) {
    let mut env = support::env();
    env.exec(&format!("{target}\n{setup}\ng = target:CreateAnimationGroup(); a = g:CreateAnimation('{kind}'); a:SetDuration(1)\n{configure}")).unwrap();
    env.advance_us(0).unwrap();
    let original = vertices(&env);
    for end in ["Stop", "Finish", "natural finish"] {
        let hit_epoch = env.state.borrow().widgets.hit_epoch();
        env.exec("g:Play()").unwrap();
        env.advance_us(500_000).unwrap();
        env.exec(midpoint).unwrap();
        if matches!(
            kind,
            "Rotation"
                | "FlipBook"
                | "VertexColor"
                | "Alpha"
                | "TextureCoordTranslation"
                | "RadialProgress"
        ) {
            assert_eq!(
                env.state.borrow().widgets.hit_epoch(),
                hit_epoch,
                "{kind} invalidated hit testing"
            );
        }
        let middle = vertices(&env);
        assert_ne!(middle, original, "{kind} scene at half time");
        if kind == "RadialProgress" {
            let swipe = middle
                .iter()
                .find(|v| v.flags & vertex_flags::COOLDOWN_SWIPE != 0)
                .unwrap();
            assert_eq!(swipe.desat_and_progress[1], 0.375);
        }
        let epoch = env.state.borrow().visual_epoch();
        env.advance_us(0).unwrap();
        assert_eq!(
            env.state.borrow().visual_epoch(),
            epoch,
            "{kind} dirtied an unchanged scene"
        );
        assert_eq!(vertices(&env), middle);
        match end {
            "Stop" => env.exec("g:Stop()").unwrap(),
            "Finish" => {
                env.exec("g:Finish()").unwrap();
                env.advance_us(0).unwrap();
            }
            _ => env.advance_us(500_000).unwrap(),
        }
        env.exec(baseline).unwrap();
        assert_eq!(vertices(&env), original, "{kind} scene after {end}");
    }
}

#[test]
fn alpha() {
    parity(
        "Alpha",
        TEXTURE,
        "target:SetAlpha(0.875)",
        "a:SetFromAlpha(0.25); a:SetToAlpha(1)",
        "assert(target:GetEffectiveAlpha() == 0.625)",
        "assert(target:GetAlpha() == 0.875)",
    );
}

#[test]
fn translation() {
    parity(
        "Translation",
        TEXTURE,
        "left = target:GetLeft()",
        "a:SetOffset(32, -8)",
        "assert(target:GetLeft() == left + 16)",
        "assert(target:GetLeft() == left)",
    );
}

#[test]
fn scale() {
    parity(
        "Scale",
        TEXTURE,
        "target:SetScale(1.25)",
        "a:SetScaleFrom(1,1); a:SetScaleTo(3,2)",
        "assert(target:GetScale() == 2.5 and target:GetHeight() == 9)",
        "assert(target:GetScale() == 1.25 and target:GetHeight() == 12)",
    );
}

#[test]
fn rotation() {
    parity(
        "Rotation",
        TEXTURE,
        "target:SetRotation(0.25)",
        "a:SetRadians(-1)",
        "assert(target:GetRotation() == -0.25)",
        "assert(target:GetRotation() == 0.25)",
    );
}

#[test]
fn line_translation() {
    parity(
        "LineTranslation",
        LINE,
        "",
        "a:SetOffset(12, -8)",
        "local _,_,x,y=target:GetStartPoint(); assert(x==-14 and y==4); _,_,x,y=target:GetEndPoint(); assert(x==26 and y==4)",
        "local _,_,x,y=target:GetStartPoint(); assert(x==-20 and y==8); _,_,x,y=target:GetEndPoint(); assert(x==20 and y==8)",
    );
}

#[test]
fn line_scale() {
    parity(
        "LineScale",
        LINE,
        "",
        "a:SetScale(2,3); a:SetOrigin('LEFT', 0, 0)",
        "local _,_,x=target:GetStartPoint(); local _,_,ex=target:GetEndPoint(); local t=target:GetThickness(); assert(x==-20 and ex==40 and t==8, ('start %s, end %s, thickness %s'):format(x,ex,t))",
        "assert(select(3,target:GetStartPoint())==-20 and select(3,target:GetEndPoint())==20 and target:GetThickness()==4)",
    );
}

#[test]
fn path() {
    parity(
        "Path",
        TEXTURE,
        "left = target:GetLeft()",
        "a:CreateControlPoint():SetOffset(0,0); local p=a:CreateControlPoint(); p:SetOrder(2); p:SetOffset(-48,20)",
        "assert(target:GetLeft() == left - 24)",
        "assert(target:GetLeft() == left)",
    );
}

#[test]
fn flipbook() {
    parity(
        "FlipBook",
        TEXTURE,
        "target:SetTexCoord(0.25,0.75,0.125,0.625)",
        "a:SetFlipBookRows(2); a:SetFlipBookColumns(2); a:SetFlipBookFrames(4)",
        "local l,t,_,b,r=target:GetTexCoord(); assert(l==0.25 and r==0.5 and t==0.375 and b==0.625)",
        "local l,t,_,b,r=target:GetTexCoord(); assert(l==0.25 and r==0.75 and t==0.125 and b==0.625)",
    );
}

#[test]
fn vertex_color() {
    parity(
        "VertexColor",
        TEXTURE,
        "target:SetVertexColor(0,1,0,1)",
        "a:SetStartColor({r=1,g=0,b=0,a=1}); a:SetEndColor({r=0,g=0,b=1,a=0.5})",
        "local r,g,b,o=target:GetVertexColor(); assert(r==0.5 and g==0 and b==0.5 and o==0.75)",
        "local r,g,b,o=target:GetVertexColor(); assert(r==0 and g==1 and b==0 and o==1)",
    );
}

#[test]
fn texture_coord_translation() {
    parity(
        "TextureCoordTranslation",
        TEXTURE,
        "target:SetTexCoord(0.125,0.75,0.25,0.875)",
        "a:SetOffset(-0.25,0.125)",
        "local l,t,_,b,r=target:GetTexCoord(); assert(l==0 and r==0.625 and t==0.3125 and b==0.9375)",
        "local l,t,_,b,r=target:GetTexCoord(); assert(l==0.125 and r==0.75 and t==0.25 and b==0.875)",
    );
}

#[test]
fn radial_progress() {
    parity(
        "RadialProgress",
        "target=CreateFrame('Cooldown','AnimatedTarget',UIParent); target:SetSize(48,48); target:SetPoint('CENTER')",
        "target:SetCooldown(42,8)",
        "a:SetFromPercent(0.25); a:SetToPercent(0.75); a:SetSmoothing('IN')",
        "assert(a:GetFromPercent()==0.25 and a:GetToPercent()==0.75)",
        "local s,d=target:GetCooldownTimes(); assert(s==42000 and d==8000)",
    );
}

#[test]
fn ordered_effects_pause_and_bounce_without_dirtying_a_frozen_frame() {
    let mut env = support::env();
    env.exec(TEXTURE).unwrap();
    env.exec(
        "
        target:SetScale(1.25)
        g=target:CreateAnimationGroup()
        local scale=g:CreateAnimation('Scale')
        scale:SetScale(4,4)
        scale:SetScaleFrom(2,2); scale:SetScaleTo(1,1)
        scale:SetOrder(2); scale:SetStartDelay(0.25); scale:SetDuration(0.75)
        local rot=g:CreateAnimation('Rotation')
        rot:SetDegrees(180); rot:SetDuration(1); rot:SetOrder(1)
        g:SetLooping('BOUNCE'); g:Play()
    ",
    )
    .unwrap();
    env.advance_us(1_000_000).unwrap();
    env.exec("assert(target:GetScale()==1.25 and math.abs(target:GetRotation()-math.pi)<0.00001)")
        .unwrap();
    env.advance_us(625_000).unwrap();
    env.exec("assert(target:GetScale()==1.875); g:Pause()")
        .unwrap();
    let frozen = vertices(&env);
    let epoch = env.state.borrow().visual_epoch();
    env.advance_us(1_000_000).unwrap();
    assert_eq!(vertices(&env), frozen);
    assert_eq!(env.state.borrow().visual_epoch(), epoch);
    env.exec("g:Play()").unwrap();
    env.advance_us(375_000).unwrap();
    env.exec("assert(target:GetScale()==1.25 and g:GetElapsed()==2)")
        .unwrap();
    let epoch = env.state.borrow().visual_epoch();
    env.advance_us(0).unwrap();
    assert_eq!(env.state.borrow().visual_epoch(), epoch);
    env.advance_us(375_000).unwrap();
    env.exec("assert(target:GetScale()==1.875); g:Stop(); assert(target:GetScale()==1.25 and target:GetRotation()==0)").unwrap();
}

#[test]
fn flipbook_and_translation_share_skewed_uvs_and_only_final_alpha_persists() {
    let mut env = support::env();
    env.exec(TEXTURE).unwrap();
    env.exec("
        target:SetTexCoord(0,0, 0.25,1, 0.75,0, 1,1)
        g=target:CreateAnimationGroup()
        local f=g:CreateAnimation('FlipBook'); f:SetFlipBookRows(1); f:SetFlipBookColumns(2); f:SetFlipBookFrames(2); f:SetDuration(1)
        local uv=g:CreateAnimation('TextureCoordTranslation'); uv:SetOffset(0.25,-0.25); uv:SetDuration(1)
        local alpha=g:CreateAnimation('Alpha'); alpha:SetFromAlpha(1); alpha:SetToAlpha(0.25); alpha:SetDuration(1)
        g:SetToFinalAlpha(true); g:Play()
    ").unwrap();
    env.advance_us(500_000).unwrap();
    env.exec("local l,t,bl,bt,r=target:GetTexCoord(); assert(l==0.5 and t==-0.125 and bl==0.75 and bt==0.875 and r==0.875)").unwrap();
    let epoch = env.state.borrow().visual_epoch();
    env.advance_us(0).unwrap();
    assert_eq!(env.state.borrow().visual_epoch(), epoch);
    env.advance_us(500_000).unwrap();
    env.exec("local l,t,bl,bt,r=target:GetTexCoord(); assert(l==0 and t==0 and bl==0.25 and bt==1 and r==0.75 and target:GetAlpha()==0.25)").unwrap();
}

#[test]
fn scale_keeps_its_origin_on_a_texture_sized_by_anchors() {
    let mut env = support::env();
    env.exec("
        local owner=CreateFrame('Frame', nil, UIParent)
        owner:SetSize(40,20); owner:SetPoint('CENTER')
        local target=owner:CreateTexture(); target:SetAllPoints(owner); target:SetTexture('image')
        g=target:CreateAnimationGroup()
        local a=g:CreateAnimation('Scale'); a:SetScaleTo(2,3); a:SetOrigin('TOPLEFT',0,0); a:SetDuration(1)
    ").unwrap();
    let original = vertices(&env);
    assert_eq!(original.len(), 4);
    env.exec("g:Play()").unwrap();
    env.advance_us(500_000).unwrap();
    let scaled = vertices(&env);
    assert_eq!(scaled[0].position, original[0].position);
    assert_eq!(
        scaled[2].position,
        [original[0].position[0] + 60., original[0].position[1] + 40.]
    );
    env.exec("g:Stop()").unwrap();
    assert_eq!(vertices(&env), original);
}
