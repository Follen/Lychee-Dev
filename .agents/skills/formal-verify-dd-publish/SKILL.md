---
name: formal-verify-dd-publish
description: Formally verify the NetEase DD local backup-pack and share backup-swap pipeline (`dd_backup.rs`, `dd_share.rs`, `dd.rs`, `engine.rs`) with TLC model checking, negative mutations, and Rust property tests. Use before or after touching DD backup packing, share form construction, backup_sn swaps, or DD share readback evidence.
---

# Formally verify DD backup-pack and share-swap pipeline

Use this skill whenever a change touches DD local backup scanning/packing, DD share form construction, `backup_sn` swapping, DD share readback evidence, or DD backup deletion/reference guards.

## Properties verified and harms prevented

Each rule below is checked exhaustively across all reachable interleavings in `formal/DdBackupSharePipeline.tla` and tested directly against the real Rust code in `crates/lychee-publish/tests/formal_invariants.rs`:

1. **PackNeverTouchesGameRoot** — Local backup packing never writes a staging file or final ZIP inside a WoW flavor directory or its parent installation root. *Harm prevented:* corrupting a user's World of Warcraft installation.
2. **PackPublishedOnlyAfterSelfVerify** — An output DD backup ZIP is atomically published only after output path containment passes, `backup_bundle` self-verifies the outer ZIP and inner MD5/size digests, and the staging temp file is removed. *Harm prevented:* uploading malformed or half-written backup archives.
3. **NoStaleComponentOnBackupSwap** — Swapping `backup_sn` to a new backup (or rebuilding from backup) never submits the previous backup's component lists, unstripped selector helper keys (`*_ids`, `*_names`), or an invalid multi-account WA binding. *Harm prevented:* `DD code 1201: 分享参数异常` rejections or silent component corruption.
4. **CrossGameAndRetailScopeSafe** — Backup swaps require the target backup's `game_type` to match the share's `target.project`, and non-retail shares (such as `game_type = 7` 无限服) never submit `retail_ui_config`. *Harm prevented:* cross-flavor backup corruption and `1201` errors on non-retail servers.
5. **ResolvedEvidenceClaimedBeforeSwapWrite** — When a share rebuilds from backup or resolves local media uploads, the resolved evidence (`SubmissionEvidence::Resolved`) is persisted in the journal claim before media PUTs and `POST /share/create` or `POST /share/modify` are sent. *Harm prevented:* crash recovery losing what components or uploaded media URLs were actually submitted.
6. **MediaEvidenceMatchesSubmittedForm** — When local image files (`logo_file`, `detail_img_files`, `display_img_files`) are combined with URLs or uploaded alone, `media_grant` assembles the final merged URL list before `resolve_submission_evidence` hashes and claims it. *Harm prevented:* permanent `Pending`/`Unknown` readback deadlock when DD returns the merged URL array.
7. **MediaUploadedAfterClaimBeforeWrite** — Local media byte PUTs run strictly after the journal claim is persisted and strictly before `POST /{resource}/{verb}` fires. *Harm prevented:* unjournaled remote uploads or publishing URLs before media bytes exist.
8. **VerifiedSwapRequiresMatchingRemoteComponents** — A share swap settles `Verified` only when remote readback confirms the new `backup_sn`, matching resolved component selections, and matching final media URLs, with the new backup reference-guarded against deletion. *Harm prevented:* false-positive `Verified` states when DD still serves stale components or stale URL-only images.
9. **PackTempCleanedOnExit** (action property) — Both successful publish and aborted packing leave no staging temp file behind. *Harm prevented:* orphaned temporary ZIP files in the output directory.

## Tools and why

- **TLA+ / TLC (`formal/DdBackupSharePipeline.tla`, `.cfg`, `scripts/verify-formal.ps1`):** Checks every reachable ordering of packing, self-verification, backup swap, media grants, journal claim, media PUTs, partial/stale-media readback, convergence, and cleanup (11 targeted negative mutations proving every rule fails on a broken transition).
- **Rust `proptest` (`crates/lychee-publish/tests/formal_invariants.rs`):** Executes the real `pack_dd_backup`, `Dd`, and `PublishEngine` code across generated addon/material/font/WTF names, all 6 WoW product lines, multi-byte CJK labels, game-root containment, deterministic ZIP equality, and mixed remote URL + local image uploads across `Share`, `Plugin`, and `WeakAura`.

## Coverage record

Check whether your diff touches any of these files or functions. If it does, run the checks below before claiming done.

- `crates/lychee-publish/src/platforms/dd_backup.rs`: `scan_dd_backup_root`, `pack_dd_backup`, `backup_bundle`, `game_type_for_product`
- `crates/lychee-publish/src/platforms/dd_share.rs`: `ShareFormMode::for_patch`, `validate_share_patch`, `build_share_form`, `resolved_selections`, `selection_diff`
- `crates/lychee-publish/src/platforms/dd.rs`: `Dd::validate`, `Dd::evidence`, `Dd::submit`, `resolve_submission_evidence`, `Dd::preflight_online`, `Dd::verify_with_diagnostic`, `Dd::readback_delete`, `Dd::backup_references`
- `crates/lychee-publish/src/engine.rs`: `PublishEngine::outcome`, `load_bounded_artifact`
- `crates/lychee-publish/src/journal.rs`: `SubmissionEvidence::Resolved`
- `crates/lychee-cli/src/publish/backup_pack.rs`: `backup_pack`

**Sync baseline:** `7efcc2c6` (`fix(publish): keep dd_share journal alias and verify media on DD upload paths`, merged with `main` `269f2485`). Move this baseline forward only after confirming that `formal/DdBackupSharePipeline.tla` and the proptests still faithfully describe the code at the new commit.

## Run the checks

Prerequisites: `java` on `PATH` and `tla2tools.jar` in `%LOCALAPPDATA%\lycheedev\tools\tla2tools.jar` (or pass `-TlaJar <path>`).

1. **Full TLA+ suite plus negative mutation proofs (15 specs, 95 mutations):**
   ```powershell
   pwsh -NoProfile -File scripts/verify-formal.ps1
   ```
2. **Real-code Rust property tests:**
   ```powershell
   cargo test -p lychee-publish --test formal_invariants dd_
   ```
3. **Read and visualize every TLA+ run with `/statechart`:**
   Use the `/statechart` skill on `formal/DdBackupSharePipeline.tla` with `formal/DdBackupSharePipeline.cfg`. When TLC finds a violation, `/statechart` gives the shortest bug path in plain words. When TLC passes, `/statechart` draws the complete state graph.

## Scope and what is left out

- **Model bounds:** `DdBackupSharePipeline.tla` abstracts the flavor set to two representative game types (`forever` vs `retail`) and two backup versions (`v1` -> `v2`) for one share. It proves protocol ordering, scope, and evidence invariants within that bound, not HTTP TLS transport, NEP DLL native FFI, or remote NetEase DD server-side changes.
- **Proptest bounds:** Generated names cover ASCII identifiers, CJK labels, all 6 products, and local filesystem containment; live remote DD API acceptance is proven separately by `verify-lycheedev` and `cargo test -p lychee-publish --test live_e2e live_e2e_dd_ -- --ignored`.

## Real bug vs modeling drift

- **Real bug:** A proptest fails on the real Rust code, OR a TLA+ invariant fails after you updated `formal/DdBackupSharePipeline.tla` to match an actual code change (for example, submitting `/share/modify` before `claim_with_evidence`, or omitting `matches_game`). Fix the product code; never weaken an invariant to make TLC pass.
- **Modeling drift:** You intentionally changed the product contract (for example, adding a new share workflow phase), and the model no longer matches the code. Update the model actions, verify every invariant still holds, add or update negative mutations in `scripts/verify-formal.ps1` so every property is proven able to fail, re-run `/statechart`, and move the **Sync baseline** forward.
- Use `/maintain-formal-verification-skill` after merges or refactors that touched covered files without rechecking this skill.
