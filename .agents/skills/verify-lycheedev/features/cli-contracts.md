# CLI contracts

CLI contracts ensure every command returns a valid `lycheedev.result.v2` JSON envelope, maps argument and runtime errors to documented exit codes, and keeps `publish plan` strictly local with zero network or journal side effects.

## Sub-features

- `contract-describe` returns the full command catalog via `describe`, per-command contracts via `describe <command>`, and expanded output schemas via `describe <command> --full`.
- `contract-plan-zero-io` validates and hashes a publishing request without creating journals, reading credentials, or contacting remote servers.
- `contract-exit-codes` returns exit code `2` with `"invalid operation ID"` when `publish status` rejects a malformed `--op-id`.
- `contract-md-gate` keeps tracked repository Markdown files restricted to the allowlist.

## How to get to it (user POV)

- Run `lycheedev.exe describe` in a terminal.
- Run `lycheedev.exe describe publish plan` (or `lycheedev.exe describe publish plan --full`) in a terminal.
- Run `lycheedev.exe publish plan --request <req.json> --config <cfg.json> --journal <dir>` in a terminal.
- Run `lycheedev.exe publish status --op-id "bad id with spaces" --config <cf-cfg.json> --journal <dir>` in a terminal.
- Run `cargo test -p lychee-cli --test contracts minimal_md_gate` in a terminal.

## Driving it with verify-lycheedev.ps1

Preconditions:

- `target/debug/lycheedev.exe` (or `target/release/lycheedev.exe`) is built with default features (including `publish`).
- `doctor` passed and wrote `$ProofDir/doctor.json` with `publish_enabled: true`.
- `$WorkDir` is an empty disposable directory and `$ProofDir` is outside `$WorkDir`.

- **Run contract suite.** Execute `pwsh -NoProfile -File .agents/skills/verify-lycheedev/scripts/verify-lycheedev.ps1 drive-contracts -Binary target/debug/lycheedev.exe -WorkDir $WorkDir -ProofDir $ProofDir`. Exit code is `0` and stdout prints `[PASS] cli-contracts | describe=0 plan=0 journal_created=False invalid_id_exit=2`.
- **Inspect proof.** Read `$ProofDir/cli-contracts.json`. Confirm `describe_exit: 0`, `plan_exit: 0`, `plan_envelope.schema: "lycheedev.result.v2"`, `plan_envelope.ok: true`, `plan_envelope.data.operation.state: "planned"`, `journal_created: false`, `invalid_id_exit: 2`, and `invalid_id_error.message` contains `"invalid operation ID"`.
- **Check Markdown gate.** Run `cargo test -p lychee-cli --test contracts minimal_md_gate`. Test passes with exit code `0`.

## Gotchas

- `publish plan` must succeed even when `--config` omits live credentials or points at an account with no DPAPI session.
- Always pass a nonexistent `--journal` path under `$WorkDir` and check `journal_created == false` immediately after `publish plan` to prove zero disk writes.
- Use a lazy-credential config such as CurseForge (`{"platform":"curseforge","account":"1"}`) with a properly quoted `--op-id` containing spaces so `publish status` reaches `journal.rs` ID validation (`exit 2`) instead of failing earlier on missing DPAPI auth (`exit 3`) or Clap token splitting.
- Builds compiled with `--no-default-features` omit `publish *`; `doctor` checks `describe` so it still runs on publish-disabled builds and reports `publish_enabled: false`.
- Do not place ad-hoc `.md` notes outside `.agents/skills/`. Only `AGENTS.md`, `README.md`, and `skills/lycheedev/SKILL.md` pass `minimal_md_gate`.
