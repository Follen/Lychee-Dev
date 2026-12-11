# Read-Only WTF Import & In-Game ReloadUI

Starting a session with `--import-wtf` reads a real retail WoW `WTF` directory without mutating it or failing on non-UTF-8 SavedVariables, and triggering in-game `ReloadUI()` reloads cleanly into generation 2 without rolling back on benign Blizzard startup errors.

## Sub-features

- `wtf-readonly-import` reads account and character SavedVariables from `D:\Game\World of Warcraft\_retail_\WTF` with UTF-8 BOM stripping and lossy non-UTF-8 recovery while leaving `WTF` byte-identical.
- `reload-ui-advance` executes `ReloadUI()` through the real in-game reload path and verifies `generation == 2` while preserving sandbox SavedVariables.
- `addon-compat-zero-regressions` confirms none of the previously seen EllesmereUI runtime errors (`NotifyInspect`, `GetFramerate`, `Animation:SetTarget`, `SecureHandlers.lua:383`, `engine/frame.lua:64`, `Blizzard_CustomAuraContainer.lua:800`) recur.

## How to get to it (user POV)

- Start the emulator pointing `--import-wtf` at the installed WoW `_retail_\WTF` and `--saved-vars` at a disposable sandbox directory.
- Open `/eui` and click `重载界面` (or run `/reload`).
- Verify the UI reloads cleanly and `/eui` still opens with imported settings intact.

## Driving it with verify-ellesmere.ps1

Preconditions:
- `verify-ellesmere.ps1 doctor` passes and `D:\Game\World of Warcraft\_retail_\WTF` exists.

- **Run journey.** Execute `& .agents/skills/verify-ellesmere/scripts/verify-ellesmere.ps1 drive-wtf-and-reload -Binary target/release/lycheedev.exe -WorkDir <work> -ProofDir <proof>`.
- **Assertions & proof.** The script snapshots file count and latest write timestamp of `WTF` before boot, boots with `--import-wtf`, verifies `EllesmereUIDB` loaded and `WTF` was untouched, triggers `/reload` (real `ReloadUI()`), verifies `generation == 2`, opens `/eui`, asserts zero forbidden regression errors in `lua_errors`, and saves `ProofDir\wtf-reload.json` and `ProofDir\after-reload.png`.

## Gotchas

- Never point `--saved-vars` inside `D:\Game\World of Warcraft`; always isolate sandbox writes under `WorkDir`.
- Headed/detached reload in debug builds can take >60s; always run this journey with the release binary (`target/release/lycheedev.exe`).
