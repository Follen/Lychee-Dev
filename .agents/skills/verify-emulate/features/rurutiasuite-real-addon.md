# Installed RurutiaSuite

Load the installed retail addon unchanged and use its actual slash command and minimap launcher.

## Sub-features

Full retail boot, addon name and initialization, options registration, launcher input and WARP texture resolution.

## How to get to it (user POV)

Mount `_retail_/Interface/AddOns/RurutiaSuite/RurutiaSuite_Mainline.toc` through `--addon`. Run `/rs` and move to the center of `LibDBIcon10_RurutiaSuite`, then click.

## Driving it with verify-emulate.ps1

Use `& $driver drive-rurutia @params`. Inspect `rurutia-run.json` for full-game boot, true evaluation and empty Lua errors. Its `-io.json` must show an unchanged isolated tree and zero notifications. The session must resolve the launcher frame, hit it on hover, deliver `LeftButton`, register the options panel and keep the stub rule map empty. Compare the two WARP images and inspect the manifest beside `rurutia-2560x1440.png`.

## Gotchas

The addon uses extensionless texture references. The launcher must reference `Media/icon` and its attached mask must reference `Media/LauncherCircleMask`. The captured scene must have no unresolved assets, including `Media/Menu/LFG.blp` and the Base UI status-bar atlases. The observation hook leaves the original button handler installed.
