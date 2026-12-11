# Slider Drag, Search Focus & Clamped Window Drag

Users can drag sliders continuously, type into and blur search `EditBox` inputs by clicking outside, and drag the main options window without losing it past the viewport edges.

## Sub-features

- `slider-drag` updates `最大镜头距离` continuously as the pointer drags across the slider track while holding `LeftButton`.
- `editbox-focus-blur` focuses `搜索模块设置...` on click (`GetCurrentKeyBoardFocus() == box`), accepts typed characters, and blurs on an outside left-click (`GetCurrentKeyBoardFocus() == nil`).
- `clamped-window-drag` moves the main EllesmereUI frame when dragged and clamps stored anchor offsets at screen edges when `SetClampedToScreen(true)` is active.

## How to get to it (user POV)

- Open `/eui` -> `全局设置` -> `常规`.
- Drag the `最大镜头距离` slider left and observe the numeric value change.
- Click the `搜索模块设置...` box, type a filter word, then click empty panel space to release keyboard focus.
- Drag the title bar across the viewport and verify the frame moves and stays on screen.

## Driving it with verify-ellesmere.ps1

Preconditions:
- `verify-ellesmere.ps1 doctor` passes.

- **Run journey.** Execute `& .agents/skills/verify-ellesmere/scripts/verify-ellesmere.ps1 drive-slider-drag-and-search -Binary target/release/lycheedev.exe -WorkDir <work> -ProofDir <proof>`.
- **Assertions & proof.** The script drags the `最大镜头距离` slider with `MouseDown`/`MouseMove`/`MouseUp` and verifies its value changes, clicks the search `EditBox`, sends `CharInput`, asserts `GetCurrentKeyBoardFocus()` is non-nil, left-clicks outside, asserts `GetCurrentKeyBoardFocus() == nil`, drags the panel header, and saves `ProofDir\slider-search-drag.json` and `ProofDir\slider-search-after.png`.

## Gotchas

- Focus blur relies on both `GLOBAL_MOUSE_DOWN` (`GetMouseFoci()` + `GetCurrentKeyBoardFocus()`) and mouse dispatch; verify `GetCurrentKeyBoardFocus()` returns `nil` after an outside click without pressing `Escape`.
