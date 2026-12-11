# Scroll-Anchored Popups & Retail FCT CVars

Opening the `战斗文本` checkbox-dropdown on a scrolled General Settings page lists all 8 Retail 12.x floating combat text options and aligns its popup directly to the scrolled button's on-screen bounds instead of its unscrolled logical coordinates.

## Sub-features

- `retail-fct-cvars` exposes all 8 `floatingCombatText*_v2` CVars plus `WorldTextScale_v2` and `SpellQueueWindow` through `C_CVar.GetCVarInfo`.
- `cross-scroll-anchor` resolves `OverlayParent`-hosted popups anchored to buttons inside a `ScrollFrame` by subtracting the scroll offset delta between anchor target and popup.
- `screen-clamp-popup` keeps tall bottom-of-panel menus clamped inside the `1920x1080` viewport.

## How to get to it (user POV)

- Open `/eui` -> `全局设置` -> `常规`.
- Scroll down to the `战斗` section.
- Click the `战斗文本` dropdown button and verify all 8 checkboxes (`伤害`, `周期性伤害`, `宠物近战伤害`, `宠物法术伤害`, `治疗`, `吸收盾`, `目标特效`, `其他人的目标特效`) appear attached to the button.

## Driving it with verify-ellesmere.ps1

Preconditions:
- `verify-ellesmere.ps1 doctor` passes.

- **Run journey.** Execute `& .agents/skills/verify-ellesmere/scripts/verify-ellesmere.ps1 drive-combat-text-and-scroll -Binary target/release/lycheedev.exe -WorkDir <work> -ProofDir <proof>`.
- **Verify CVar discovery & scroll alignment.** The script checks all 8 `floatingCombatText*_v2` CVars via `C_CVar.GetCVarInfo`, scrolls the General Settings scroll frame via real `MouseWheel` events, clicks the `战斗文本` dropdown button at its scrolled screen coordinates, asserts the opened `cbMenu` has height `>= 200px` (all 8 rows, never an empty 8px strip) and sits within viewport bounds aligned to the scrolled button, and saves `ProofDir\combat-text-open.png` and `ProofDir\combat-text-scroll.json`.

## Gotchas

- `Combat Text` filters out any CVar for which `C_CVar.GetCVarInfo(key)` returns `nil`; if all 8 return `nil`, the dropdown silently collapses to `无` with an 8px empty menu.
- Because `menu` is parented to `EllesmereUI.OverlayParent()` (outside the `ScrollFrame`), scrolling must invalidate external anchor dependents without marking internal scroll-child layouts dirty.
