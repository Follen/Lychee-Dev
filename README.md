# Lychee Dev Toolkit

Lychee Dev helps addon authors work with World of Warcraft client data, UI source,
and a local Lua workbench.

The Rust CLI covers pinned UI source, local and CDN game data, texture and video
exports, offline Windows 2D UI emulation (`emulate`), Live v2 workbench operations,
and add-on publishing. Use `--no-default-features` when building or installing to
omit publishing and emulation, or select `--features emulate|emulate-render|emulate-gui`.

## Build or install

Use Rust 1.99.0 on Windows. Build from the repository root.

```powershell
cargo build --workspace
./target/debug/lycheedev.exe describe
```

To install the local build on your PATH, run
`cargo install --path crates/lychee-cli --locked`.

Use `lycheedev describe` to see available commands and
`lycheedev describe products` to see a command's JSON schemas and examples.

[Agent workflow](skills/lycheedev/SKILL.md) · [Contributing](AGENTS.md)

## Channels and pinned queries

`products` lists the six publishing products. Source and data queries also accept
`ptr`, `ptr2`, `beta`, `classic-ptr`, `classic-beta`, and `classic-era-ptr`.
Use `source sync --product ptr` to fetch PTR, then compare it with retail using
`source diff --from retail --to ptr`. Use `--ref <branch>` to select a Git ref
directly. For a diff, use `--before-ref` or `--after-ref`.

Use `data build-info --product ptr --cdn=us` to obtain both build keys. Pass the
pair as `--build-key <hex> --cdn-key <hex>` with `--cdn` to replay that build.
`--cdn-product <TACT-code>` selects a product directly. In SQL queries,
`--hotfix` makes unqualified table names read the effective, patched rows.

## Local storage

On Windows, `LYCHEEDEV_HOME` defaults to `%LOCALAPPDATA%\lycheedev`.
Its `cache/` holds rebuildable downloads and indexes. Its `state/live/`,
`state/publish/`, and `state/emulate/` hold workbench, publication, and emulator
session records outside the game tree.
`LYCHEEDEV_CACHE_DIR` can point to a separate cache directory.

`cache status` shows sizes and active roots. `cache prune` frees unreachable
snapshot and CDN objects. `cache clean --scope dbd` clears cached table
definitions. Other scopes are `cdn`, `snapshots`, `mirrors`, `listfile`,
`tact`, `emulate`, and `all`. CDN cleanup preserves routing information.
