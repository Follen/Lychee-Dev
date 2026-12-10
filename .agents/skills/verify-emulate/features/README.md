# Emulate Verification Feature Map

This index maps user-facing `lycheedev emulate` journeys to their verification specs.

| Feature | Spec | Covered Surface |
| --- | --- | --- |
| Real Addon Events Page Slice | [events-page-slice.md](events-page-slice.md) | `addon/Lychee Dev.toc` `/dev` Events page, `A_Admin` health reaction, `2560x1440` `uiScale=1.0` |
| Headless Deterministic Replay | [headless-replay.md](headless-replay.md) | `emulate run` stdout-only zero-disk-write contract, 3-process identical hashes |
| Render & Visual Diff | [render-visual-diff.md](render-visual-diff.md) | `emulate screenshot` atomic PNG+manifest, `emulate visual-diff` pass and negative fault rejection |
| Detached Session Lifecycle | [session-lifecycle.md](session-lifecycle.md) | `emulate start`, `apply` idempotency + `if_revision`, `inspect`, `stop` cleanup |
| Architecture and loader contracts | [arch-invariants.md](arch-invariants.md) | The emulator owns its Lua VM and typed API surface. Its public commands preserve the separation from the live client. |
| Installed RurutiaSuite | [rurutiasuite-real-addon.md](rurutiasuite-real-addon.md) | Load the installed retail addon unchanged and use its actual slash command and minimap launcher. |
| Six bound Base UI products | [six-product-boot.md](six-product-boot.md) | Boot each product directly with its own installed data and bound source archive. |
| Native headed workbenches | [headed-workbench.md](headed-workbench.md) | Operate both addon windows inside the native Win32 workbench and capture the currently running host. |
| Full 2D UI render pipeline | [render-pipeline.md](render-pipeline.md) | All six builds, 3-mask/6-wrap/filter/texel-bias, font flags, `ps_ffxcolorcorrection` + colorblind post-process, and frame-step/hover latency. |
| A_Admin Actions & Scenarios | [admin-and-scenarios.md](admin-and-scenarios.md) | `inspect --kind actions` (52 ops), read-only `A_Admin` probe isolation, and `combat-demo`/`party-demo`/`raid-demo` scenarios. |
| WTF Import, Keybindings, /fstack & Audio | [savedvars-wtf-audio-fstack.md](savedvars-wtf-audio-fstack.md) | Read-only `--import-wtf` + sandbox `--saved-vars`, `SetBindingClick` chords, `/fstack` reload persistence, reload UX, and real `SoundKitEntry` audio. |
