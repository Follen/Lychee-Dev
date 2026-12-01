# Lychee Dev Toolkit

Lychee Dev helps addon authors work with World of Warcraft client data, UI source,
and a local Lua workbench.

This branch starts the Rust implementation. The CLI can list supported products and
describe its command contracts offline. Domain commands show which phase will
implement them.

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
