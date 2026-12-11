# Feature: Tooltips, Switched Page Visibility & Module APIs

## Scope

Verifies four real-world `EllesmereUI` regressions across layout, visibility alpha propagation, `C_Spell.GetSpellInfo`, and `C_StringUtil.CreateSecondsFormatter`:

1. **Dual-anchored widget tooltip text** (`重叠循环`): hovering a row shows EllesmereUI's tooltip box (`FULLSCREEN_DIALOG`/`TOOLTIP` strata) with `tt.text` vertically and horizontally contained inside the tooltip frame (auto-height re-measured against resolved pinned span width).
2. **Switched page & content header alpha** (`动作条 -> 条显示`): showing a previously hidden frame (`contentHeaderFrame`, cached scroll pages) propagates `effective_alpha` from its parent so the header bar selector, Quick Keybind button, and live action bar preview render visibly (`effective_alpha >= 0.9`).
3. **`C_Spell.GetSpellInfo` pages** (`单位框体 -> 主框体`, `姓名板 -> 常规`, `体验优化 -> 位移警报`): renders populated option rows with zero `attempt to call field 'GetSpellInfo' (a nil value)` errors.
4. **Linear interval curve `SecondsFormatter`** (`大秘境工具 -> 打断追踪器`): formats intermediate durations through `SetMaxIntervalCurve` without throwing `invalid interval curve result`.

## Driver Command

```powershell
.agents/skills/verify-ellesmere/scripts/verify-ellesmere.ps1 drive-pages-and-tooltips
```

## Proof Artifacts

- `pages-tooltips.json`
- `tooltip-aligned.png`
- `actionbars-header.png`
- `unitframes-main.png`
