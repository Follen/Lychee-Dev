# Read-Only WTF Import, SavedVariables, Keybindings, /fstack & Real Audio

## Sub-features

- `--import-wtf <PATH>` (with optional `--wtf-account` / `--wtf-character`) imports real account and character `.lua` SavedVariables strictly read-only without ever writing to any WoW installation root; pairing with `--saved-vars <SAFE_DIR>` layers sandbox overrides on top and flushes only to `<SAFE_DIR>`.
- Real WoW keybinding dispatch (`SetBinding`, `SetBindingClick`, `SetOverrideBindingClick`, modifier chords, `ACTIONBUTTON1..12`, UI toggles) fires bound buttons on keyboard input while respecting focused `EditBox` priority.
- Built-in `/fstack` / `/framestack` (and `--fstack` / `Ctrl+Shift+F` in headed mode) toggles live cursor frame-stack HUD inspection and survives `ReloadUI()`.
- Reload progress banner + window title `[Reloading...]` renders before synchronous reload and restores on completion; `Ctrl+Shift+R` triggers manual hot-reload.
- `--audio` decodes WoW `.ogg` / `.mp3` / `.wav` assets (via `SoundKitEntry` DB2 + CASC / loose addon files) through the non-blocking 48 kHz stereo `AudioEngine` and honors `StopSound` and volume CVars.

## How to get to it (user POV)

1. Run `lycheedev emulate start --addon <dir> --headed --watch --fstack --audio --import-wtf "D:/Game/World of Warcraft/_retail_/WTF" --saved-vars ./sv-sandbox`.
2. Press bound hotkeys (e.g. `1`, `SHIFT-1`, `F`), toggle `/fstack` via chat or `Ctrl+Shift+F`, edit addon Lua or press `Ctrl+Shift+R` to hot-reload with visual progress feedback.
3. Stop cleanly (`emulate stop`) and verify `./sv-sandbox` received updated SavedVariables while the source `WTF` directory is byte-identical.

## Driving it with verify-emulate.ps1

Run `& .agents/skills/verify-emulate/scripts/verify-emulate.ps1 drive-wave4-ux`. It stages an isolated fake `WTF/Account/<Acct>/<Realm>/<Char>/SavedVariables/` tree, verifies `--import-wtf` loads both scopes with zero mutations to the WTF tree, verifies `SetBindingClick` keychord dispatch triggers button `OnClick`, and verifies `/fstack` toggles and persists across `ReloadUI()`.

## Gotchas

- `emulate run` is strictly read-only: even with `--saved-vars` and `ReloadUI()`, it writes zero files to disk.
- Real `SoundKitEntry` audio decoding requires local WoW CASC + cached listfile/DBD; offline runs without CASC degrade silently without blocking the UI thread.
