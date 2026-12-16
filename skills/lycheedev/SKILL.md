---
name: lycheedev
description: Inspect Lychee Dev Toolkit commands and resolve World of Warcraft product names. Use for addon development workflow questions about toolkit capabilities, pinned UI source, game data, assets, the local workbench, or addon publishing.
---

# Lychee Dev Toolkit

Use the installed `lycheedev` executable for toolkit work. Check the binary's
command catalog before choosing a domain or assembling a command.

## Workflow

1. Run `lycheedev describe` to discover commands, product aliases, and exit codes
   for the installed build.
2. Run `lycheedev describe <command path>` for compact CLI flags, input schema,
   file schemas, and examples. Pass `--full` when you need the complete expanded
   `Envelope` JSON Schema.
3. Resolve colloquial server names through `lycheedev products --resolve <alias>`
   or pass the product alias directly via `--product`.
4. Read the JSON result (`lycheedev.result.v2`) and the process exit status. Use
   returned `hints` to correct invalid arguments. Preserve any partial coverage
   (`gap_summary`, `truncated`, `unknown_count`) in your report.

## Products

Use these aliases to interpret the user's request. Verify the selected product
through the CLI before using a client folder, source ref or CDN key.

<!-- product-aliases:start -->
| Product | Aliases |
| --- | --- |
| `retail` | 正式服, 零售服, 国服正式服, `retail`, `_retail_` |
| `classic` | 怀旧服, 大灾变, 熊猫人, 熊猫人服, `mop`, `classic`, `_classic_` |
| `classic-era` | 60永久怀旧, 永久60, 经典旧世, 60怀旧, `classic-era`, `_classic_era_` |
| `titan` | 泰坦重铸, 时光服, 国服时光, `wlk`, `wotlk`, Titan Reforge, `titan`, `_classic_titan_` |
| `forever` | 无限服, 国服无限服, `forever`, `wowf`, `_forever_` |
| `anniversary` | 周年服, 20周年服, `tbc`, `anniversary`, `_anniversary_` |
<!-- product-aliases:end -->

## Quick Recipes

Most commands work in a single call across all 6 WoW flavors (`retail`, `classic`, `classic-era`, `anniversary`, `titan`, `forever`) using local WoW auto-discovery and managed caches under `%LOCALAPPDATA%\lycheedev\cache`:

```bash
# Pinned Blizzard UI source & installed third-party addons (--addon <Name|Path>)
lycheedev source sync --product 正式服
lycheedev source context --product 正式服 C_Spell.GetSpellInfo
lycheedev source query --product 正式服 --addon Auctionator Search
lycheedev source build --dir ./MyAddon --output myaddon.lycsrc
lycheedev source diff --before-product classic --after-product retail --filter C_Spell --change added
lycheedev source validate --addon Auctionator --product 正式服 --flow
lycheedev source export-defs --product 正式服 --output ./defs

# Game data (auto-discovers local WoW, listfile, WoWDBDefs, and public TACT keys)
lycheedev data build-info --product 正式服
lycheedev data listfile SpellName --extension db2 --limit 10
lycheedev data db2 --product 正式服 SpellName --limit 10
lycheedev data db2 --product 无限服 --hotfix SpellName --id 16814
lycheedev data sql --product 正式服 --hotfix "SELECT ID, Name_lang FROM effective.ChrClasses LIMIT 5"
lycheedev data sql --product 正式服 "SELECT * FROM meta.tables LIMIT 10"
lycheedev data graph --product 正式服 --table SpellName --id 133 --depth 1

# Wago hotfix records across regions, with optional DBD field names
lycheedev data online-hotfix SpellName --record-id 1335595 --build 71346
lycheedev data online-hotfix SpellName --build 1.60.1.71346 --locale enUS --decode

# Asset export (resolves CASC path via managed listfile; enforces game-root guard)
lycheedev asset export --product 正式服 --path interface/icons/inv_misc_questionmark.blp --output icon.png

# Offline Windows 2D UI emulation (`evidence_kind = "emulated"`, never substitutes for `live`)
lycheedev emulate inspect --kind doctor
lycheedev emulate inspect --kind actions
lycheedev emulate start --addon ./addon --headed --watch --fstack --audio --import-wtf "D:/Game/World of Warcraft/_retail_/WTF" --saved-vars ./sandbox/saved --scenario raid-demo
lycheedev emulate run --addon ./addon --channel retail --viewport 2560x1440 --ui-scale 1.0 --slash /dev
lycheedev emulate screenshot --addon ./addon --slash /dev --out ./dev.png
lycheedev emulate visual-diff --reference ./ref.png --candidate ./cand.png --heatmap ./diff.png

# Local Live v2 workbench & addon publishing
lycheedev live doctor --installation "D:/Game/World of Warcraft/_retail_"
lycheedev publish backup-pack --platform dd --product 无限服 --scan-only
lycheedev publish plan --request release.json
```

## Managed Caches & Explicit Overrides

- `LYCHEEDEV_HOME` defaults to `%LOCALAPPDATA%\lycheedev` on Windows.
  Live sessions and publish journals use its out-of-tree `state/live/` and
  `state/publish/` directories. The rebuildable cache uses `cache/`
  (override with `LYCHEEDEV_CACHE_DIR`).
  Stores compiled `.lycsrc` source snapshots, hash-verified CDN objects,
  `community-listfile.csv` + fast `db2-ids.json`, `WoWDBDefs` `.dbd` schemas,
  and community `wowdev/TACTKeys` (`WoW.txt`) plus extracted per-build public keys.
- **Explicit overrides**: pass `--client <WoW root>` (or `LYCHEEDEV_WOW_ROOT`),
  `--cdn=cn` (remote CDN without local install), `--locale zhCN|enUS`,
  `--snapshot <file>`, `--dbd <file|dir>`, `--hotfix=<DBCache.bin>`,
  `--keys <WoW.txt|json>` (or `LYCHEEDEV_TACT_KEYS`), `LYCHEEDEV_SOURCE_MIRROR`,
  `LYCHEEDEV_LISTFILE`, `LYCHEEDEV_DBD_DIR`, or `LYCHEEDEV_OFFLINE=1` to keep
  runs strictly offline.

Source and data also support `ptr`, `ptr2`, `beta`, `classic-ptr`,
`forever-ptr` (alias `forever ptr`, folder `_classic_beta_`, CDN `wow_classic_beta`),
and `classic-era-ptr`. Publishing uses the six products in
the alias table. Use `source sync --ref <branch>` and `source query --ref
<branch> <symbol>` for an explicit Git revision. Compare channels with
`source diff --from retail --to ptr`, or select refs with `--before-ref` and
`--after-ref`. When validating a custom ref, pass `--product` to select its
TOC flavor, and `--interface <VERSION>` if the snapshot lacks Blizzard TOCs.
`LYCHEEDEV_SOURCE_MIRROR` selects an existing Git mirror. An empty value uses
the managed mirror in `cache/mirrors/`.

For a historical CDN build, pass `--cdn=us --build-key <hex> --cdn-key <hex>`
using the pair from `data build-info`. Use `--cdn-product <TACT-code>` with
`--cdn` for a direct product selection. With `--hotfix`, SQL resolves
unqualified table names to `effective`.

Use `cache status` for file counts, bytes and registered roots, `cache prune`
to discard unreachable snapshots and CDN objects, and `cache clean --scope
<cdn|snapshots|mirrors|dbd|listfile|tact|emulate|wago|all>` to clear a selected scope.

Wago queries include all builds and locales by default. Use `--product`,
`--client` or `--cdn` to resolve a build, or pass a full `--build a.b.c.d`
to select the DBD for that branch. Raw records retain their Wago IDs and
payloads. Each query reads up to two pages by default. Pass the returned
`next_page` to `--page` to continue. Offline replay requires the same
provider search, starting page and page count.

## Evidence Routing (Never Conflate Domains)

- `source` (`static`): fast cross-channel API/taint/secret/flow static checks (no game client needed).
- `data` / `asset` (`build_data`): authoritative DB2/SQL/Hotfix/CASC facts for a pinned build.
- `emulate` (`emulated`): deterministic offline Lua 5.1/Elune UI runtime, `A_Admin` scenarios, and D3D11/DirectWrite 2D screenshots. Keep `emulate` results distinct from real `Wow.exe` behavior.
- `live` (`live_observed`): authoritative in-client behavior, protected UI, combat lockdown, and real WoW rendering.
- `publish` (`publish`): external release packaging and upload.

## Safety boundaries

- `--import-wtf` reads account and character settings without writing to WoW installations. Use `--saved-vars` for sandbox output.
- Keep inspection offline when the task only needs command or product metadata.
- Use the returned safe destination for exports. Keep output outside game
  installations and use the managed addon path for installation changes.
- Pin the source revision and data build when reporting a client-specific fact.
- For Live work, require current client identity and a fresh workbench session.
  Keep two clients on the same installation bound to their own sessions.
- Honor protected and forbidden UI, combat restrictions, and secret values.
  Keep secret values out of logs and reports.
- Use the current managed binding and persist intent before input. Recover
  submitted or uncertain operations from their original record.
- Treat publishing and deletion as external writes. Obtain the user's
  authorization for the specific operation and verify its result.

Cite the command and selected product when presenting findings. Describe the
runtime coverage the evidence actually supports.
