# Lychee Dev Toolkit

Lychee Dev helps addon authors work with World of Warcraft client data, UI source,
and a local Lua workbench.

The Rust CLI covers pinned UI source, local and CDN game data, texture and video
exports, Live v2 workbench operations, and add-on publishing. Use
`--no-default-features` when building or installing to omit publishing.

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
