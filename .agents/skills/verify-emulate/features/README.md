# Emulate Verification Feature Map

This index maps user-facing `lycheedev emulate` journeys to their verification specs.

| Feature | Spec | Covered Surface |
| --- | --- | --- |
| Real Addon Events Page Slice | [events-page-slice.md](events-page-slice.md) | `addon/Lychee Dev.toc` `/dev` Events page, `A_Admin` health reaction, `2560x1440` `uiScale=1.0` |
| Headless Deterministic Replay | [headless-replay.md](headless-replay.md) | `emulate run` stdout-only zero-disk-write contract, 3-process identical hashes |
| Render & Visual Diff | [render-visual-diff.md](render-visual-diff.md) | `emulate screenshot` atomic PNG+manifest, `emulate visual-diff` pass and negative fault rejection |
| Detached Session Lifecycle | [session-lifecycle.md](session-lifecycle.md) | `emulate start`, `apply` idempotency + `if_revision`, `inspect`, `stop` cleanup |
