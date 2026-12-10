# AGENTS.md

## Repository

- Lychee Dev uses a Rust workspace and a Lua workbench addon.
- `release/version.json` is the release version authority. Keep the Cargo workspace version in sync.
- Follow [poteto-mode](.agents/skills/poteto-mode/SKILL.md) for implementation and verification.
- Work in the assigned checkout. Preserve unrelated edits.
- Get task authorization before committing, pushing or releasing.

## Contracts

- The code owns command names, flags, exit codes, schemas and product identities.
- Use `lycheedev describe` to inspect the command catalog and command contracts.
- Reuse `lychee-core` contracts across crates. Keep parser behavior and schemas aligned.
- Keep product identity separate from the installed folder.
- Keep the Skill alias table aligned with the product catalog.
- Keep three Markdown documents outside `.agents/skills/`
  - `README.md`
  - `AGENTS.md`
  - `skills/lycheedev/SKILL.md`
- Keep CLI flags, exit codes and schemas in code. Keep run diaries out of the repository.
- Remove retired interfaces with their callers. Skip legacy compatibility layers.

## Safety

- Resolve and validate output paths against game roots before writing.
- Use a managed addon installation and keep Live actions bound to the selected client.
- Honor combat, protected UI and secret-value boundaries.
- Persist input intent before sending. Recover uncertain operations from their original record.

## Automated Gates

| Rule | Automated Gate |
| --- | --- |
| Three Markdown docs outside `.agents/skills/` | `contracts::minimal_md_gate` |
| Product alias table matches `ProductCatalog::ALL` | `contracts::skill_product_table_matches_catalog` |
| Command schemas, help text, examples, and feature matrix | `contracts::all_commands_have_valid_schemas` across `--no-default-features`, `publish`, `emulate`, `emulate-render`, `emulate-gui` |
| Zero legacy `.lycheedev` directory paths | `contracts::legacy_directory_paths_are_absent` |
| Release profile supports `sql.rs` `catch_unwind` | `contracts::release_profile_matches_unwind_requirement` |
| Storage path helpers return `io::Result` (no `.expect`) | `contracts::core_storage_paths_avoid_expect` |
| Source guard soundness & empty-TOC `--interface` error | `lychee-wow-lua` & `lychee-source` `audit_regressions` |
| Live cleanup/dead-lock, Publish & Emulate idempotency | `lychee-live` / `lychee-publish` / `lychee-emulate*` tests + `scripts/verify-formal.ps1` (28 TLA+ models, 204 negative mutations) + crate `formal_invariants` proptests |
| Emulate boundary isolation (no `lychee-live`, no `daemon.rs`, stdout-only `run`) | `contracts::emulate_crates_never_depend_on_lychee_live_or_enter_daemon` + `contracts::emulate_run_is_non_mutating_stdout_only_and_tags_emulated_evidence` |
| Release version alignment across Cargo, npm, channel, and addon | `contracts::release_version_matches_binary` + `lychee-live::delivery::tests::compiled_in_payload_digest_matches_addon_and_templates` |
| Opt-in live E2E isolation & publish hardening regressions | `lychee-publish` `contracts::live_e2e_tests_are_strictly_ignored_and_opt_in` + `hardening_regressions` |

## Handoff

- Run `cargo build --workspace`, `cargo test --workspace` and
  `cargo clippy --workspace --all-targets -- -D warnings`.
- Run `pwsh -NoProfile -File scripts/verify-formal.ps1` with TLC available.
- Verify all CLI feature configurations when changing command registration.
- Report the checks you ran and their outcomes. Keep static, build-data, emulated, and real-client evidence distinct.
- Keep temporary files in ignored `.tmp/` and remove completed-task material.
