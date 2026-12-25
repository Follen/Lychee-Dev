use lychee_emulate::{
    AlignmentLevel, BlizzardBootMode, BytecodeCachePolicy, EmulateSession, FallbackIntlProvider,
    FallbackTextMeasurer, NullDataProvider, RuntimeProfile, SessionConfig,
};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

struct EmptyFiles;
impl lychee_emulate::SourceLayer for EmptyFiles {
    fn list_addon_dirs(&self, _origin: lychee_emulate::SourceOrigin) -> Vec<String> {
        Vec::new()
    }
    fn list_addon_tocs(&self, _origin: lychee_emulate::SourceOrigin, _addon: &str) -> Vec<String> {
        Vec::new()
    }
    fn read_file(
        &self,
        _origin: lychee_emulate::SourceOrigin,
        _rel_path: &str,
    ) -> Option<Arc<[u8]>> {
        None
    }
    fn resolve_case_insensitive(
        &self,
        _origin: lychee_emulate::SourceOrigin,
        _rel_path: &str,
    ) -> Option<String> {
        None
    }
    fn layer_digest(&self) -> String {
        "bench-empty".to_owned()
    }
}

fn new_session() -> EmulateSession {
    let profile = RuntimeProfile::from_channel_alias(
        "retail",
        "12.1.7",
        71586,
        120107,
        "enUS",
        AlignmentLevel::InterfaceOnly,
    )
    .expect("profile");
    EmulateSession::with_ports(
        SessionConfig {
            profile,
            ..SessionConfig::default()
        },
        Arc::new(EmptyFiles),
        Arc::new(NullDataProvider),
        Rc::new(FallbackTextMeasurer),
        Arc::new(FallbackIntlProvider),
        BlizzardBootMode::OfflineMinimal,
        BytecodeCachePolicy::Disabled,
    )
    .expect("session")
}

fn main() {
    let mut errors = 0u64;

    // 1. Cold boot (5 fresh sessions)
    let t0 = Instant::now();
    for _ in 0..5 {
        let mut s = new_session();
        if s.fire_startup_events().is_err() {
            errors += 1;
        }
    }
    let cold_boot_ms = t0.elapsed().as_secs_f64() * 1000.0 / 5.0;

    // 2. Pure Lua VM loop (table lookup, string equality, pairs, string.sub, conditionals)
    let mut s = new_session();
    s.fire_startup_events().expect("startup");
    let t1 = Instant::now();
    let vm_out = s
        .eval_addon_lua(
            r#"
            local t = {}
            for i = 1, 200 do
                t["key_" .. i] = i
            end
            local sum = 0
            local target = "key_100"
            for iter = 1, 400 do
                for k, v in pairs(t) do
                    if k == target then
                        sum = sum + v * 2
                    elseif string.sub(k, 1, 4) == "key_" then
                        sum = sum + v
                    end
                end
            end
            return tostring(sum)
            "#,
        )
        .expect("vm bench");
    let vm_compute_ms = t1.elapsed().as_secs_f64() * 1000.0;
    if vm_out != "8080000" {
        errors += 1;
    }

    // 3. OnUpdate dispatch (200 frames x 40 widgets = 8,000 callbacks)
    s.eval_addon_lua(
        r#"
        _G.__bench_ticks = 0
        for i = 1, 40 do
            local f = CreateFrame("Frame", "BenchUpd" .. i, UIParent)
            f:SetSize(20, 20)
            f:SetPoint("TOPLEFT", UIParent, "TOPLEFT", i * 10, -i * 5)
            f:SetScript("OnUpdate", function(self, dt)
                _G.__bench_ticks = _G.__bench_ticks + 1
            end)
        end
        "#,
    )
    .expect("setup onupdate");
    let t2 = Instant::now();
    s.step_frames(200).expect("step frames");
    let onupdate_ms = t2.elapsed().as_secs_f64() * 1000.0;
    let ticks = s
        .eval_addon_lua("return tostring(_G.__bench_ticks)")
        .expect("ticks");
    if ticks != "8000" {
        errors += 1;
    }

    // 4. Event dispatch (1,000 events x 20 listeners = 20,000 callbacks)
    s.eval_addon_lua(
        r#"
        _G.__bench_events = 0
        for i = 1, 20 do
            local f = CreateFrame("Frame", "BenchEvt" .. i, UIParent)
            f:RegisterEvent("UNIT_HEALTH")
            f:SetScript("OnEvent", function(self, ev, unit)
                if unit == "player" then
                    _G.__bench_events = _G.__bench_events + 1
                end
            end)
        end
        "#,
    )
    .expect("setup events");
    let t3 = Instant::now();
    for _ in 0..1000 {
        s.fire_event("UNIT_HEALTH", &[serde_json::json!("player")])
            .expect("fire event");
    }
    let event_dispatch_ms = t3.elapsed().as_secs_f64() * 1000.0;
    let ev_cnt = s
        .eval_addon_lua("return tostring(_G.__bench_events)")
        .expect("ev_cnt");
    if ev_cnt != "20000" {
        errors += 1;
    }

    // 5. UI Layout stress (200 anchored frames + geometry readback)
    let t4 = Instant::now();
    let lay_out = s
        .eval_addon_lua(
            r#"
            local prev = UIParent
            for i = 1, 200 do
                local f = CreateFrame("Frame", "BenchLay" .. i, UIParent)
                f:SetSize(40, 12)
                f:SetPoint("TOPLEFT", prev, "BOTTOMLEFT", 0, -1)
                prev = f
            end
            return tostring(prev:GetWidth())
            "#,
        )
        .expect("layout");
    s.step_frames(2).expect("layout step");
    let ui_layout_ms = t4.elapsed().as_secs_f64() * 1000.0;
    if lay_out != "40" {
        errors += 1;
    }

    // 6. GC heap pressure & collection
    let gc_before: f64 = s
        .eval_addon_lua("collectgarbage('collect'); return tostring(collectgarbage('count'))")
        .expect("gc before")
        .parse()
        .unwrap_or(0.0);
    let t5 = Instant::now();
    s.eval_addon_lua(
        r#"
        local tmp = {}
        for i = 1, 20000 do
            tmp[i] = { a = i, b = "s" .. i }
        end
        tmp = nil
        collectgarbage("collect")
        "#,
    )
    .expect("gc bench");
    let gc_cycle_ms = t5.elapsed().as_secs_f64() * 1000.0;
    let gc_after: f64 = s
        .eval_addon_lua("return tostring(collectgarbage('count'))")
        .expect("gc after")
        .parse()
        .unwrap_or(0.0);

    // 7. Atomic reload (3 iterations)
    let t6 = Instant::now();
    for _ in 0..3 {
        if s.reload_atomic().is_err() {
            errors += 1;
        }
    }
    let reload_ms = t6.elapsed().as_secs_f64() * 1000.0 / 3.0;

    println!(
        "{{\"cold_boot_ms\":{cold_boot_ms:.3},\"vm_compute_ms\":{vm_compute_ms:.3},\"onupdate_ms\":{onupdate_ms:.3},\"event_dispatch_ms\":{event_dispatch_ms:.3},\"ui_layout_ms\":{ui_layout_ms:.3},\"gc_cycle_ms\":{gc_cycle_ms:.3},\"reload_ms\":{reload_ms:.3},\"gc_before_kb\":{gc_before:.1},\"gc_after_kb\":{gc_after:.1},\"errors\":{errors}}}"
    );
}
