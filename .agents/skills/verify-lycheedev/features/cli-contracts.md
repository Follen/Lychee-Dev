# CLI contracts

CLI contracts ensure every command returns a valid `lycheedev.result.v2` JSON envelope, maps argument and runtime errors to documented exit codes, and keeps `publish plan` strictly local with zero network or journal side effects.

## Sub-features

- `contract-describe` returns machine-readable command schemas via `describe`.
- `contract-plan-zero-io` validates a publishing request without creating journals, reading credentials, or contacting remote servers.
- `contract-exit-codes` returns exit code `2` for invalid identifiers or arguments.
- `contract-md-gate` keeps repository Markdown files restricted to the tracked allowlist.

## How to get to it (user POV)

- Run `lycheedev.exe describe publish plan` in a terminal.
- Run `lycheedev.exe publish plan --request <req.json> --config <cfg.json> --journal <dir>` in a terminal.
- Run `lycheedev.exe publish status --op-id <invalid> --config <cfg.json> --journal <dir>` in a terminal.
- Run `cargo test -p lychee-cli --test contracts minimal_md_gate` in a terminal.

## Driving it with verify-lycheedev.ps1

Preconditions:

- `target/debug/lycheedev.exe` (or `target/release/lycheedev.exe`) is built.
- `doctor` passed and wrote `$ProofDir/doctor.json`.
- `$WorkDir` is an empty disposable directory and `$ProofDir` is outside `$WorkDir`.

- **Run contract suite.** Execute `pwsh -NoProfile -File .agents/skills/verify-lycheedev/scripts/verify-lycheedev.ps1 drive-contracts -Binary target/debug/lycheedev.exe -WorkDir $WorkDir -ProofDir $ProofDir`. Exit code is `0` and stdout prints `[PASS] cli-contracts | describe=0 plan=0 journal_created=False invalid_id_exit=2`.
- **Inspect proof.** Read `$ProofDir/cli-contracts.json`. The JSON shows `describe_exit: 0`, `plan_exit: 0`, `journal_created: false`, `invalid_id_exit: 2`, and a `lycheedev.result.v2` `plan_envelope`.
- **Check Markdown gate.** Run `cargo test -p lychee-cli --test contracts minimal_md_gate`. Test passes with exit code `0`.

## Gotchas

- `publish plan` must still succeed even when `--config` omits live credentials or points at an account with no DPAPI session.
- Always pass a nonexistent `--journal` path under `$WorkDir` so the assertion `journal_created == false` proves zero disk writes.
- Do not place ad-hoc `.md` notes at the repository root. Only `AGENTS.md`, `README.md`, `skills/lycheedev/SKILL.md`, and ignored directories such as `.agents/skills/` pass `minimal_md_gate`.
