# DD backup packing and share publishing

DD backup packing and share publishing lets an author scan a local WoW flavor directory, pack a self-verified NetEase DD backup ZIP (`manifest.json` plus component archives), upload it, create a configuration share with fine-grained selectors, swap `backup_sn` on an existing share without `DD code 1201`, and clean up safely under reference guards.

## Sub-features

- `dd-backup-scan` lists available addons, materials, fonts, WTF root files, and `account/server/name` role selectors without writing any archive.
- `dd-backup-pack` packs selected or `--all` components into a deterministic outer ZIP outside all protected game roots and self-verifies it against `backup_bundle` before atomic publish.
- `dd-backup-upload-plan` validates the packed ZIP against DD `backup` `upload` (`publish plan`) with zero journal writes and matching BLAKE3 digest.
- `dd-share-selector-plan` validates DD `share` `create` and `update` requests with selector fields (`known_addon_ids`, `unknown_addon_ids`, `material_names`, `font_names`, `wtf_role_ids`, `known_wa_ids`, `unknown_wa_ids`, `*_update_*`, `retail_ui_config`) and rejects mixed raw+selector groups offline.
- `dd-share-backup-swap-live` proves end-to-end live DD `game_type: 7` (无限服) pack v1 -> upload -> share create -> ref-guard -> pack v2 -> upload -> minimal `backup_sn` swap update -> explicit selector update -> ref-guard -> delete share and both backups with zero remote traces.

## How to get to it (user POV)

- Run `lycheedev.exe describe publish backup-pack` and `lycheedev.exe describe publish plan`.
- Run `lycheedev.exe publish backup-pack --product 无限服 --scan-only` (or `--root <flavor-dir> --scan-only`).
- Run `lycheedev.exe publish backup-pack --root <flavor-dir> --game-type 7 --name MyBackup --all --output <out.zip>`.
- Run `lycheedev.exe publish plan --request <req.json>` / `publish preflight` / `publish run` / `publish status` / `publish delete`.

## Driving it with verify-lycheedev.ps1

Preconditions:

- `doctor` passed on the built `lycheedev.exe`.
- `$WorkDir` and `$ProofDir` are separate directories (`$ProofDir` outside `$WorkDir`).
- For live remote DD E2E verification, `drive-auth -Platform dd -Account <id>` reports `authenticated: true` and `LYCHEEDEV_LIVE_E2E=1` is explicitly opted in.

- **Offline real-binary pack, containment, and plan proof.** Run:
  ```powershell
  pwsh -NoProfile -File .agents/skills/verify-lycheedev/scripts/verify-lycheedev.ps1 drive-dd-pack `
    -Binary target/debug/lycheedev.exe `
    -WorkDir $WorkDir `
    -ProofDir $ProofDir
  ```
  Confirm exit code `0`, stdout `[PASS] dd-backup-pack | ...`, and inspect `$ProofDir/dd-backup-pack.json`: `scan_exit == 0`, `game_root_guard_exit == 4`, `pack_exit == 0`, `upload_plan_exit == 0`, `blake3_matches == true`, `share_swap_plan_exit == 0`, and `journal_created == false`.
- **Live self-cleaning DD backup-pack and share-swap E2E.** Run:
  ```powershell
  $env:LYCHEEDEV_LIVE_E2E = "1"
  cargo test -p lychee-publish --test live_e2e live_e2e_dd_ -- --ignored --nocapture --test-threads=1
  ```
  Confirm `live_e2e_dd_backup_and_share`, `live_e2e_dd_private_backup_and_disposable_plugin`, and `live_e2e_dd_public_wa` all pass with zero remote leaks.
- **Cleanup and proof retention.** Run `cleanup -WorkDir $WorkDir -ProofDir $ProofDir` and confirm `$ProofDir/dd-backup-pack.json` remains intact.

## Gotchas

- DD backup names are capped at 14 Unicode characters; names longer than 14 characters fail locally before packing or upload.
- `publish backup-pack` refuses to write `--output` inside the WoW flavor directory or its parent WoW installation directory (exit code `4`).
- Swapping `backup_sn` on a DD share without explicit selectors automatically rebuilds every component group from `/backup/detail` for the new backup; passing an explicit empty array (for example `"material_names": []`) clears that group instead.
- Non-retail shares (such as `game_type: 7` 无限服) strip `retail_ui_config`; retail layout selectors require `game_type: 10001`.
- Non-empty WA selections (`known_wa_ids` / `unknown_wa_ids`) require exactly one selected WTF account whose `extra.wa_account_info` maps every chosen WA UID.
- Live NetEase DD retains `/backup/detail?sn=<id>` as an immutable `200 code=0` snapshot even after `/backup/delete`; complete `/backup/list` absence is DD's authoritative backup deletion proof.
