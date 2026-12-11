---
name: verify-ellesmere
description: Drive the installed retail EllesmereUI addon suite (23 addons) through the release Lychee Dev emulate CLI and D3D11/WARP captures to verify real-world WoW UI interactions (dropdown ellipsis truncation, mutual exclusion, scroll-anchored popups, Retail FCT CVars, slider drag, EditBox focus/blur, clamped window drag, read-only --import-wtf, and in-game ReloadUI). Use after changing emulator layout, text rendering, input dispatch, CVar defaults, animations, or reload semantics.
---

# Verify EllesmereUI in Lychee Dev Emulate

## Launch

Build the release `lycheedev.exe` binary from this checkout, then run the verification driver with isolated `WorkDir` (scratch sessions + sandbox SavedVariables) and `ProofDir` (preserved evidence):

```powershell
cargo build --release -p lychee-cli
$driver = '.agents/skills/verify-ellesmere/scripts/verify-ellesmere.ps1'
$params = @{
    Binary   = (Resolve-Path target/release/lycheedev.exe).Path
    WorkDir  = "$env:TEMP/lychee-verify-ellesmere-work"
    ProofDir = "$env:TEMP/lychee-verify-ellesmere-proof"
}
```

Each drive starts its own detached session (`emulate start --channel retail --locale zhCN --viewport 1920x1080 --scenario none`) with a unique session ID recorded under `WorkDir\sessions.json`. A session is ready when `emulate start` returns `ok = true` with a live `pid`, Named Pipe path, and `EllesmereUI` in `loaded_addons`.

Two concurrent verification runs are safe as long as each passes a distinct `WorkDir` and `ProofDir` (each run uses a unique session ID prefix and its own sandbox `--saved-vars` directory; the installed retail WoW client and `WTF` directory are read-only inputs).

## Doctor

```powershell
& $driver doctor @params
```

Inspect `ProofDir\doctor.json` before driving any journey. Doctor fails fast if:
- `Binary` is missing or lacks `emulate-render` / `emulate-gui` capabilities.
- Windows runtime prerequisites (`d3d11.dll`, `dwrite.dll`, `d2d1.dll`) are unavailable.
- `D:\Game\World of Warcraft\_retail_\Interface\AddOns\EllesmereUI*` has fewer than 20 installed addons or `WTF` is unreadable.

## Drive

Run all five mapped user journeys and always clean up scratch sessions afterward:

```powershell
try {
    foreach ($action in 'doctor','drive-dropdowns-and-ellipsis','drive-combat-text-and-scroll','drive-slider-drag-and-search','drive-wtf-and-reload','drive-pages-and-tooltips') {
        & $driver $action @params
    }
} finally {
    & $driver cleanup @params
}
```

See [features/README.md](features/README.md) for the user-facing journey specifications.

## Evidence

All proof artifacts live in `ProofDir` and survive `cleanup`:

| Action | Proof files in `ProofDir` | What it proves |
| --- | --- | --- |
| `doctor` | `doctor.json` | Compiled emulate capabilities, Windows DLL readiness, installed `EllesmereUI*` count, and WTF path visibility. |
| `drive-dropdowns-and-ellipsis` | `dropdowns-ellipsis.json`, `eui-buttons-ellipsis.png`, `eui-buttons-ellipsis.png.manifest.json`, `dropdown-switch.png` | `EUI 按钮` renders single-line `...` ellipsis cleanly left of the `v` arrow; clicking dropdown B automatically closes dropdown A (`IsMouseOver` + `IsMouseButtonDown` + `GLOBAL_MOUSE_DOWN`). |
| `drive-combat-text-and-scroll` | `combat-text-scroll.json`, `combat-text-open.png`, `combat-text-open.png.manifest.json` | Retail 12.x `floatingCombatText*_v2` CVars populate all 8 checkboxes in `战斗文本`; after scrolling the General page, opening `战斗文本` aligns the popup directly to the scrolled button (not offset by `scroll_vertical`) and clamps cleanly on screen. |
| `drive-slider-drag-and-search` | `slider-search-drag.json`, `slider-search-after.png` | Dragging `最大镜头距离` updates the slider value and CVar live; clicking the search `EditBox` sets `GetCurrentKeyBoardFocus()`, typing filters, clicking outside fires blur (`GetCurrentKeyBoardFocus() == nil`), and dragging the clamped panel stays in viewport bounds. |
| `drive-wtf-and-reload` | `wtf-reload.json`, `after-reload.png` | Read-only `--import-wtf` loads a real WoW `WTF` directory without failing on non-UTF-8 bytes or modifying a single file in `WTF`; real in-game `ReloadUI()` advances `generation` from `1` to `2` with zero regressions on `NotifyInspect`, `GetFramerate`, `SetTarget`, `SecureHandlers`, or `Blizzard_CustomAuraContainer`. |
| `drive-pages-and-tooltips` | `pages-tooltips.json`, `tooltip-aligned.png`, `actionbars-header.png`, `unitframes-main.png` | Hovering `重叠循环` keeps widget tooltip text strictly inside the tooltip frame; switching to `动作条 -> 条显示` shows the top content header (`effective_alpha >= 0.9`); `单位框体 -> 主框体`, `姓名板 -> 常规`, `体验优化 -> 位移警报`, and `大秘境工具 -> 打断追踪器` render with zero `GetSpellInfo` / `invalid interval curve` errors. |

Proof standards:
- Every journey exercises real user actions (`emulate apply` slash commands and pointer/keyboard inputs), never internal widget setters to fake success.
- Every journey captures both the action transcript/state assertions AND rendered D3D11/WARP PNG screenshots + manifests.
- `--import-wtf` verifies before/after file mtime and count across the real `WTF` tree to prove zero host-client mutation.

## Cleanup

```powershell
& $driver cleanup @params
```

Cleanup stops ONLY the session IDs recorded in `WorkDir\sessions.json` via `emulate stop` (never kills processes by image name), removes `WorkDir`, and leaves `ProofDir` untouched.

## Helpers

- [scripts/verify-ellesmere.ps1](scripts/verify-ellesmere.ps1): self-contained PowerShell driver supporting `doctor`, each `drive-*` journey individually, and `cleanup`.
- Use `/maintain-verification-skill` when EllesmereUI layout or `lycheedev emulate` CLI contracts change.
