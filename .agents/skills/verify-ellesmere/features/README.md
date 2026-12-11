# EllesmereUI Emulate Verification Feature Map

This index maps real-world retail `EllesmereUI` interactive UX journeys driven through `lycheedev emulate` and verified by [verify-ellesmere.ps1](../scripts/verify-ellesmere.ps1).

| Feature | Spec | Covered Surface |
| --- | --- | --- |
| Dropdown Ellipsis & Mutual Exclusion | [dropdowns-and-ellipsis.md](dropdowns-and-ellipsis.md) | `EUI 按钮` single-line DirectWrite `...` trimming, `IsMouseOver`, `IsMouseButtonDown`, `GLOBAL_MOUSE_DOWN`, switching open dropdowns |
| Scroll-Anchored Popups & Retail FCT CVars | [scroll-popups-and-cvars.md](scroll-popups-and-cvars.md) | `C_CVar.GetCVarInfo` for Retail `floatingCombatText*_v2` CVars, scrolling General Settings, `战斗文本` 8-checkbox menu anchored across `ScrollFrame` |
| Slider Drag, Search Focus & Clamped Window Drag | [slider-search-and-window-drag.md](slider-search-and-window-drag.md) | Live slider pointer drag, `EditBox` click focus + `GetCurrentKeyBoardFocus()` + outside-click blur, `SetClampedToScreen(true)` window drag |
| Read-Only WTF Import & In-Game ReloadUI | [wtf-import-and-reload.md](wtf-import-and-reload.md) | Non-UTF-8 tolerant `--import-wtf` zero-mutation check, `ReloadUI()` generation advance, zero regressions on `NotifyInspect`, `GetFramerate`, `Animation:SetTarget`, `SecureHandlers`, and `Blizzard_CustomAuraContainer` |
| Tooltips, Switched Page Visibility & Module APIs | [pages-headers-and-tooltips.md](pages-headers-and-tooltips.md) | Dual-anchored widget tooltip text inside box, `set_visible` `effective_alpha` propagation on `动作条 -> 条显示` header & cached pages, `C_Spell.GetSpellInfo` (`单位框体`, `姓名板`, `位移警报`), and linear interval curve `SecondsFormatter` (`打断追踪器`) |
