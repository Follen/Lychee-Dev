# Publish lifecycle

Publish lifecycle lets an author validate, create, update, read back, and delete supported plugins, WeakAura strings, backups, and config shares across platforms without replaying uncertain writes or deleting referenced backups.

## Sub-features

- `publish-plan` validates request payloads, archives, and metadata locally before any network write.
- `publish-run-status` submits an idempotent create or update recorded in a journal and settles uncertain operations via read-only `publish status`.
- `publish-ref-guard` blocks backup deletion (`exit 5`) while an active config share references that backup.
- `publish-delete` removes a verified deletable resource and confirms deletion through platform-specific absence and detail or tombstone readback.

## How to get to it (user POV)

- Run `lycheedev.exe publish plan --request <req.json> --config <cfg.json> --journal <dir>`.
- Run `lycheedev.exe publish run --request <req.json> --config <cfg.json> --journal <dir>`.
- Run `lycheedev.exe publish status --op-id <id> --config <cfg.json> --journal <dir>`.
- Run `lycheedev.exe publish delete --op-id <id> --config <cfg.json> --journal <dir>`.

## Driving it with verify-lycheedev.ps1

Preconditions:

- `doctor` and `drive-contracts` passed.
- For offline lifecycle verification, `cargo test -p lychee-publish -p lychee-cli` is available.
- For live remote E2E verification, `drive-auth` reports `authenticated: true` in the same `--journal` store that `publish run` will use (or credentials are supplied via `--config`), and the user authorized creating disposable private test resources.

- **Offline full lifecycle suite.** Run `cargo test -p lychee-publish -p lychee-cli`. All offline loopback, replay, ref-guard, and CLI tests pass with exit code `0`.
- **Live create, update, and readback cycle (DD, Blackbox, ModUs).** For each disposable private resource, run `publish plan` (exit `0`), `publish run` for `create` (and `update` with `target.id` where supported), then `publish status` confirming `data.operation.state: "verified"` (or `exit 6` on Blackbox WA awaiting moderation).
- **Live backup reference guard.** With a share referencing the new backup, run `publish delete --op-id <backup-op> ...`. Confirm exit code `5` and error mentioning the active share reference.
- **Live cleanup in dependency order.** Run `publish delete` on the share first (`exit 0`, `state: "deleted"`), then on each remaining deletable resource (`backup`, `weak_aura`, and deletable `plugin` targets) confirming `exit 0` and `state: "deleted"`.
- **NewBee read-only live check.** Run `ncc whoami -o json` and `publish status` against an existing read-only journal bound to the logged-in `uid` and existing `mod_id` / `file_id`. Confirm exit code `0` and `state: "verified"`.

## Gotchas

- `publish run`, `status`, and `delete` read DPAPI sessions from `<journal>\sessions`. Passing a fresh `--journal $WorkDir\journal` without saving a session there (or supplying inline/env credentials in `--config`) fails with missing auth even when the default store is logged in.
- Once an operation reaches a terminal journal state (`verified`, `rejected`, or `deleted`), `publish status` returns the stored outcome offline without hitting remote endpoints.
- Official `ncc` (`0.1.29`) has no CLI delete command for NewBee addons, WeakAuras, or UI packs. Never push disposable test versions to real user NewBee projects.
- CurseForge requires both an upload `token` and a Core API `key` in `--config`. Report it honestly as skipped when live credentials are not configured.
- Blackbox re-hosts accepted plugin archives under `/wow/wow_module_file/` behind CDN HTTP 403, does not support CLI deletion of created plugins, and leaves newly created WAs in `AuditState=1` (`exit 6`).
- ModUs project `create` verifies when `project/detail` publishes a non-empty `logo` alongside all text fields; `update` image mutations (`imagesOps`, `screenshotBase64sReqs`, `images`) remain `exit 6` by contract until image-byte readback is available.
- DD backup creation rejects a top-level `name` in `/backup/pre_create`. The CLI strips it and applies the name via `/backup/modify_name`. Live DD retains `/backup/detail` as an immutable snapshot after `/backup/delete`, so DD backup deletion readback verifies absence from the complete `/backup/list`.
