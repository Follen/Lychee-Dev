# Render & Visual Diff

## Sub-features

- Headless D3D11/WARP rendering to an offscreen `DXGI_FORMAT_R8G8B8A8_UNORM_SRGB` target at `2560x1440`.
- Atomic PNG-first then `.manifest.json` publication (`ScreenshotManifestNeverTorn`).
- `emulate visual-diff` passing on identical captures and rejecting an injected pixel fault with a heatmap PNG.

## How to get to it (user POV)

Capture two PNGs + manifests with `lycheedev emulate screenshot --adapter warp --out ...`, then compare them via `lycheedev emulate visual-diff --reference ... --candidate ... --heatmap ...`.

## Driving it with verify-emulate.ps1

```powershell
pwsh -NoProfile -File .agents/skills/verify-emulate/scripts/verify-emulate.ps1 -Action drive-visual-diff -WorkDir $work -ProofDir $proof
```

Observable end state:
- `visual-diff-pass.json` reports `comparable = true`, `passed = true`.
- `visual-diff-fault.json` reports `comparable = true`, `passed = false` when a 20×20 red patch is injected into a copy of the candidate PNG.
- `visual-diff-heatmap.png` exists in `$ProofDir`.

## Gotchas

- Output paths inside any detected WoW installation root are rejected by `safe_output_path`; always write captures outside game roots.
- Comparing captures with different manifests (`build`, `viewport`, `ui_scale`, or `font_hash`) returns `comparable = false`, `passed = false`.
