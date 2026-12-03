# Publish lifecycle

Publish lifecycle lets an author validate, upload or create, update, read back, and delete plugins, WeakAura strings, backups, and config shares across supported platforms without replaying uncertain writes or deleting referenced backups.

## Sub-features

- `publish-plan` validates request payloads, archives, and metadata locally before any network write.
- `publish-run-status` submits an idempotent write recorded in a journal and confirms remote state via read-only `publish status`.
- `publish-ref-guard` blocks backup deletion (`exit 5`) while an active config share references that backup.
- `publish-delete` removes a verified resource and confirms deletion through list absence and detail or tombstone readback.

## How to get to it (user POV)

- Run `lycheedev.exe publish plan --request <req.json> --config <cfg.json> --journal <dir>`.
- Run `lycheedev.exe publish run --request <req.json> --config <cfg.json> --journal <dir>`.
- Run `lycheedev.exe publish status --op-id <id> --config <cfg.json> --journal <dir>`.
- Run `lycheedev.exe publish delete --op-id <id> --config <cfg.json> --journal <dir>`.

## Driving it with verify-lycheedev.ps1

Preconditions:

- `doctor` and `drive-contracts` passed.
- For offline lifecycle verification, `cargo test -p lychee-publish -p lychee-cli` is available.
- For live remote E2E verification, `drive-auth` reports `authenticated: true` for the target platform and the user authorized creating disposable private test resources.

- **Offline full lifecycle suite.** Run `cargo test -p lychee-publish -p lychee-cli`. All offline loopback, replay, ref-guard, and CLI tests pass with exit code `0`.
- **Live plugin, WeakAura, backup, and share cycle (DD, Blackbox, ModUs).** For each resource, run `publish plan` (exit `0`), `publish run` with a disposable private payload and isolated `--journal $WorkDir\journal`, then `publish status` confirming `state: "verified"` (or `exit 6` on Blackbox WA awaiting moderation).
- **Live backup reference guard.** With a share referencing the new backup, run `publish delete --op-id <backup-op> ...`. Confirm exit code `5` and error mentioning the active share reference.
- **Live cleanup in dependency order.** Run `publish delete` on the share first (`exit 0, state: "deleted"`), then on the backup, WeakAura, and plugin (`exit 0, state: "deleted"`).
- **NewBee read-only live check.** Run `ncc whoami -o json` and `publish status` against an existing read-only journal bound to the logged-in `uid` and existing `mod_id` / `file_id`. Confirm exit code `0` and `state: "verified"`.

## Gotchas

- Official `ncc` (`0.1.29`) has no CLI delete command for NewBee addons, WeakAuras, or UI packs. Never push disposable test versions to real user NewBee projects.
- CurseForge requires a live API token in `--config`. Report it honestly as skipped when no live token is configured.
- Blackbox re-hosts accepted plugin archives under `/wow/wow_module_file/` behind CDN HTTP 403 and leaves newly created WAs in `AuditState=1` (`exit 6`).
- ModUs project creation with icons or screenshots remains `exit 6` by contract until image readback is available.
- DD backup creation rejects a top-level `name` in `/backup/pre_create`. The CLI strips it and applies the name via `/backup/modify_name`.
