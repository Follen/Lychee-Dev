use lychee_emulate::{HostInputEvent, input_dispatch::MemoryClipboard};
use proptest::prelude::*;
use std::sync::Arc;

#[path = "support/files.rs"]
mod files;
#[path = "support/scene_env.rs"]
mod support;

#[test]
fn combat_cancels_protected_drag_on_motion_or_release() {
    for release_first in [false, true] {
        let mut env = support::env();
        env.exec("f=CreateFrame('Frame','Mover',UIParent); f:SetSize(16,16); f:SetPoint('CENTER'); f:SetMovable(true)").unwrap();
        {
            let mut state = env.state.borrow_mut();
            let id = state.widgets.get_id_by_name("Mover").unwrap();
            state.widgets.get_mut(id).unwrap().is_protected = true;
        }
        env.exec("f:StartMoving(); start=f:GetLeft()").unwrap();
        env.exec("assert(f:IsDragging())").unwrap();
        env.state.borrow_mut().world.in_combat = true;
        if release_first {
            env.exec("f:StopMovingOrSizing()").unwrap();
        } else {
            let mut clipboard = MemoryClipboard::default();
            for x in [1., 5.] {
                let result = env.dispatch_input_with_clipboard(
                    &HostInputEvent::MouseMove { x, y: 1. },
                    &mut clipboard,
                );
                assert!(result.lua_errors.is_empty());
            }
        }
        env.exec("assert(f:GetLeft()==start)").unwrap();
        env.exec("assert(not f:IsDragging())").unwrap();
    }
}

#[test]
fn combat_preserves_protected_resize_bounds() {
    let mut env = support::env();
    env.exec("f=CreateFrame('Frame','Bounded',UIParent); f:SetResizeBounds(1,2,20,30)")
        .unwrap();
    let mut state = env.state.borrow_mut();
    let id = state.widgets.get_id_by_name("Bounded").unwrap();
    state.widgets.get_mut(id).unwrap().is_protected = true;
    state.world.in_combat = true;
    drop(state);
    for op in [
        "f:SetMinResize(3,4)",
        "f:SetMaxResize(10,11)",
        "f:SetResizeBounds(3,4,10,11)",
    ] {
        let _ = env.exec(op);
        env.exec("local a,b,c,d=f:GetResizeBounds(); assert(a==1 and b==2 and c==20 and d==30)")
            .unwrap();
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::with_cases(24)
    })]
    #[test]
    fn frame_writes_follow_combat_at_the_time_of_each_call(
        protected in any::<bool>(), forbidden in any::<bool>(),
        steps in prop::collection::vec(any::<bool>(), 1..7),
    ) {
        let mut files = files::Files::default();
        files.add("Writer", "Writer.toc", "writer.lua");
        files.add("Writer", "writer.lua", r#"
            function WritePanel(frame, n, shown)
                assert(not issecure())
                pcall(frame.SetWidth, frame, 10+n)
                pcall(frame.SetAttribute, frame, 'n', n)
                pcall(frame.SetShown, frame, shown)
            end
        "#);
        let mut env = support::env_for_source("retail", "12.0.5", 120005, Arc::new(files));
        env.load_addon("Writer").unwrap();
        env.exec("f=CreateFrame('Frame','Panel',UIParent); f:SetWidth(10); f:SetAttribute('n',0)").unwrap();
        {
            let mut s = env.state.borrow_mut();
            let id = s.widgets.get_id_by_name("Panel").unwrap();
            let frame = s.widgets.get_mut(id).unwrap();
            frame.is_protected = protected;
            frame.forbidden = forbidden;
        }
        let (mut width, mut attr, mut shown) = (10, 0, true);
        for (i, combat) in steps.into_iter().enumerate() {
            env.state.borrow_mut().world.in_combat = combat;
            let n = i + 1;
            let next_shown = !shown;
            env.exec(&format!("WritePanel(f,{n},{next_shown})")).unwrap();
            if !(forbidden || protected && combat) {
                (width, attr, shown) = (10+n, n, next_shown);
            }
            let expected = format!("assert(InCombatLockdown()=={combat} and f:GetWidth()=={width} and f:GetAttribute('n')=={attr} and f:IsShown()=={shown})");
            prop_assert!(env.exec(&expected).is_ok(), "{}", expected);
        }
    }
    #[test]
    fn nested_events_snapshot_listeners_and_hooks(
        registered in any::<bool>(), keep in any::<bool>(), hidden in any::<bool>(),
        extra_hook in any::<bool>(), bound in any::<bool>(),
    ) {
        let mut env = support::env();
        env.state.borrow_mut().world.target_guid = Some("unit".into());
        env.exec(&format!(r#"
            local a = CreateFrame('Frame')
            local b = CreateFrame('Frame')
            local outer, inner = 'UPDATE_CHAT_WINDOWS','PLAYER_TARGET_CHANGED'
            local log = {{}}
            local function mark(v) log[#log+1] = v end
            a:RegisterEvent(outer)
            if {registered} then b:RegisterEvent(outer) end
            b:RegisterEvent(inner)
            b:SetScript('OnEvent',function(_, event)
                if event==inner then
                    mark('inner')
                    if {keep} then b:RegisterEvent(outer) else b:UnregisterEvent(outer) end
                    if {hidden} then b:Hide() end
                    if not {bound} then b:SetScript('OnEvent', nil) end
                else mark('b') end
            end)
            a:SetScript('OnEvent',function()
                mark('main')
                if {extra_hook} then a:HookScript('OnEvent',function() mark('late') end) end
                ClearTarget()
                mark('return')
            end)
            a:HookScript('OnEvent',function() mark('hook') end)
            ResetChatColors()
            result=table.concat(log,',')
            log={{}}
            ResetChatColors()
            again=table.concat(log,',')
        "#)).unwrap();
        let suffix = if registered && keep && bound { ",b" } else { "" };
        let late = if extra_hook { ",late" } else { "" };
        let now_registered = if keep && bound { ",b" } else { "" };
        let assertion = format!("assert(result=='main,inner,return,hook{suffix}',result); assert(again=='main,return,hook{late}{now_registered}',again)");
        prop_assert!(env.exec(&assertion).is_ok(), "{}", assertion);
    }
}
