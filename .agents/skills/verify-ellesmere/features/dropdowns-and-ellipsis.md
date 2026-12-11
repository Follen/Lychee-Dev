# Dropdown Ellipsis & Mutual Exclusion

Dropdown controls in EllesmereUI Global Settings truncate long localized summaries with a `...` ellipsis before the chevron arrow and automatically close any open dropdown when the user opens another dropdown or clicks outside.

## Sub-features

- `ellipsis-trimming` clips bounded single-line `FontString` labels (`SetWordWrap(false)` + `SetMaxLines(1)`) with DirectWrite `...` inside `wrap_width` without overlapping the `v` arrow.
- `dropdown-mutual-exclusion` closes an open dropdown menu when clicking a second dropdown button via `GLOBAL_MOUSE_DOWN`, `IsMouseButtonDown("LeftButton")`, and geometry-based `IsMouseOver()`.
- `menu-item-click` keeps the menu open while clicking a checkbox row inside it because parent `menu:IsMouseOver()` remains `true` while hovering child rows.

## How to get to it (user POV)

- Open EllesmereUI Options via `/eui` (or clicking the minimap `E` button out of combat).
- Inspect the `EUI 按钮` dropdown on the `常规` tab.
- Click `EUI 选项语言` to open its list, then click `重叠循环` (or another dropdown) and confirm only one menu remains visible.

## Driving it with verify-ellesmere.ps1

Preconditions:
- `verify-ellesmere.ps1 doctor` passes with installed `EllesmereUI*` addons and release `lycheedev.exe`.

- **Boot & open `/eui`.** Run `& .agents/skills/verify-ellesmere/scripts/verify-ellesmere.ps1 drive-dropdowns-and-ellipsis -Binary target/release/lycheedev.exe -WorkDir <work> -ProofDir <proof>`.
- **Verify ellipsis capture.** The script captures `ProofDir\eui-buttons-ellipsis.png` and verifies the `EUI 按钮` label frame has `word_wrap = false`, `max_lines = 1`, and a constrained width strictly left of its chevron arrow texture.
- **Verify mutual exclusion.** The script clicks the `EUI 选项主题` dropdown button (verifying 1 open popup menu), then clicks the `EUI 选项语言` dropdown button, steps frames so `OnUpdate` runs, and asserts `open_menu_count == 1` (never 2 simultaneous open menus), saving `ProofDir\dropdown-switch.png` and `ProofDir\dropdowns-ellipsis.json`.

## Gotchas

- Always start with `--scenario none` (not `party-demo`, which sets `InCombatLockdown() == true` and causes EllesmereUI to block opening `/eui`).
- Do not call `menu:Hide()` directly from Lua; always drive pointer down/up events so `GLOBAL_MOUSE_DOWN`, `IsMouseButtonDown`, and `IsMouseOver` are exercised on the real path.
