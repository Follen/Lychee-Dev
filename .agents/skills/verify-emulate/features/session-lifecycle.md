# Detached Session Lifecycle

## Sub-features

- `emulate start` spawns a detached host process without `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
- Hardened Named Pipe (`O:<owner>D:P(A;;GA;;;<owner>)(A;;GA;;;SY)`) verified by `(pid, creation_time)`.
- `emulate apply` enforces `AtMostOnceCommit` (idempotent `request_id` replay) and `StaleRevisionRejected` (`if_revision` mismatch exits `4`).
- `emulate stop` shuts down the pipe server cleanly and removes its state descriptor.

## How to get to it (user POV)

Start a session with `emulate start`, send `emulate apply` with `--request-id` and `--if-revision`, retry the exact request, send a stale `--if-revision`, inspect state, and finish with `emulate stop`.

## Driving it with verify-emulate.ps1

Run `& $driver drive-slice @params`. The session stops in a finally block. Inspect `slice-stop.json` for the same host PID and `stopped = true`. Cleanup retries any recorded session with a remaining descriptor.

## Gotchas

- Reusing a `--request-id` with a different payload returns exit code `4` (conflict) instead of silently re-applying.
- Always run `-Action cleanup` after failed runs so detached hosts created in `$WorkDir` are stopped cleanly.
