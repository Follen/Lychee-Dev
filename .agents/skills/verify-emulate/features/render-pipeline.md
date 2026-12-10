# Full 2D UI Render Pipeline Across All Six Builds

Verify that all six WoW build families and the native D3D11 UI renderer match `Wow.exe` 2D shading, masking, wrapping, filtering, font rasterization, and post-processing contracts.

## Sub-features

UNORM display-space blending and six hardware blend states (`DISABLE`, `BLEND`, `ALPHAKEY` at `128/255`, `ADD`, `MOD`, `MOD2X`) with semi-transparent blend promotion, pre-tint Rec.601 desaturation, three simultaneous `MaskTexture` slots with 9-slice UV remapping, all six `ps_ui.bls` wrap modes (`CLAMP`, `REPEAT`, `CLAMPTOBLACK`, `CLAMPTOBLACKADDITIVE`, `CLAMPTOWHITE`, `MIRROR`), per-texture `TRILINEAR`/`LINEAR`/`NEAREST` sampler filtering and `texelSnappingBias`, smooth anti-aliased `Cooldown` radial swipes, `OUTLINE`/`THICKOUTLINE`/`MONOCHROME`/`SLUG` font flags, and CVar-driven `ps_ffxcolorcorrection` (`contrast`, `brightness`, `gamma`) plus colorblind simulation with identity bypass.

## How to get to it (user POV)

Run `emulate run --channel <product>` across all six products (`retail`, `forever`, `classic`, `titan`, `anniversary`, `classic-era`) exercising `Texture:SetTexture(path, hWrap, vWrap, filterMode)`, `AddMaskTexture`, `SetTextureSliceMargins`, `SetTexelSnappingBias`, `FontString:SetFont(..., flags)`, and `SetCVar("contrast"/"brightness"/"gamma"/"colorblindSimulator")`. In a detached session, capture before/after WARP screenshots with `emulate screenshot` and compare with `emulate visual-diff`, plus benchmark `step_clock` and `mouse_move` latency.

## Driving it with verify-emulate.ps1

Use `& $driver drive-render-pipeline @params`. Expect:

- `render-pipeline-six-builds.json` with all six channels booting `full_game`, returning `eval_result == "true"`, zero Lua errors, and zero disk writes.
- `render-pipeline-base.png` and `render-pipeline-post.png` with valid manifests, zero missing assets, and `render-pipeline-post-diff.json` proving comparable pixels changed when post-process CVars turned non-identity.
- `render-pipeline-perf.json` recording `10x step_clock` and `10x mouse_move` elapsed times within budget.

## Gotchas

Default CVars (`contrast=50`, `brightness=50`, `gamma=1.0`, `colorblindSimulator=0`) must stay identity so normal frames bypass the extra fullscreen post-process render target. Changing `gamma`, `contrast`, or `colorblindSimulator` triggers the `vs_post`/`ps_post` pass automatically. Ensure `D:\Game\World of Warcraft` and all six bound `.lycsrc` snapshots are present in local cache.
