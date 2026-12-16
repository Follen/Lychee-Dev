# Lychee Dev Toolkit

[![License: AGPL-3.0-only](https://img.shields.io/badge/license-AGPL--3.0--only-blue.svg)](LICENSE)
[![Platform: Windows x64](https://img.shields.io/badge/platform-Windows%20x64-0078D6.svg)](#install-and-build)
[![npm: lycheedev](https://img.shields.io/npm/v/lycheedev.svg)](https://www.npmjs.com/package/lycheedev)
[![Rust: Edition 2024](https://img.shields.io/badge/rust-edition%202024-orange.svg)](#install-and-build)

[English](#english) · [简体中文](#简体中文) · [Agent Skill](skills/lycheedev/SKILL.md) · [Contributing](AGENTS.md) · [License](LICENSE)

---

## English

Lychee Dev Toolkit is a native Windows x64 Rust CLI (`lycheedev`) and in-game Lua workbench addon (`/dev`) for World of Warcraft addon development. It covers six workflows in one binary: pinned UI source indexing and static validation, local and CDN game data queries (DB2, SQL, relation graphs, hotfixes), texture and video asset exports, offline 2D Windows UI emulation, live client workbench sessions, and multi-platform addon publishing.

Every CLI command prints one `lycheedev.result.v2` JSON envelope to `stdout`, uses a fixed set of exit codes, and publishes its own JSON Schema through `lycheedev describe`. Both developers and AI agents can inspect the installed binary directly instead of guessing flags.

### For AI agents

Use the installed `lycheedev` binary as the source of truth for commands, flags, product aliases, and schemas. A ready-to-load agent skill ships in this repository at [skills/lycheedev/SKILL.md](skills/lycheedev/SKILL.md) and inside the npm package at `payload/skill/SKILL.md`.

1. Run `lycheedev describe` to list all commands, exit codes, and product aliases compiled into the binary.
2. Run `lycheedev describe <group> <command>` to read compact CLI arguments, input and output schemas, file schemas, and two runnable examples. Pass `--full` when you need the expanded `Envelope` JSON Schema.
3. Run `lycheedev products --resolve <alias>` to normalize colloquial server names (including Chinese aliases), or pass the alias directly to `--product`.
4. Read `schema`, `ok`, `exit_code`, `data`, `error`, `hints`, and `meta` from `stdout`. Follow returned `hints` to fix invalid arguments, and preserve any partial coverage fields (`gap_summary`, `truncated`, `unknown_count`) in reports.

#### Output envelope (`lycheedev.result.v2`)

```json
{
  "schema": "lycheedev.result.v2",
  "ok": true,
  "exit_code": 0,
  "data": {},
  "error": null,
  "hints": [],
  "meta": {
    "command": "products"
  }
}
```

#### Exit codes

| Code | Name | Meaning |
| --- | --- | --- |
| `0` | `Complete` | Command completed. |
| `2` | `InvalidArgs` | Invalid CLI flags, missing required arguments, or unknown command or product. |
| `3` | `CapabilityOrEnv` | Missing local environment dependency, unsupported platform, or unavailable runtime capability. |
| `4` | `InvalidInputOrProtocol` | Malformed input file, stale revision, or protocol mismatch. |
| `5` | `ExternalOrBusinessFailure` | External service error, validation failure, or business rule rejection. |
| `6` | `Pending` | Operation submitted and waiting on remote or in-client completion. |
| `7` | `Cancelled` | Operation cancelled. |
| `8` | `Internal` | Unexpected internal error. |

#### Evidence domains

Keep results separated by domain. Never report static analysis or offline emulation as live `Wow.exe` behavior.

| Domain | `evidence_kind` | What it proves |
| --- | --- | --- |
| `source` | `static` | Cross-channel API signatures, references, diffs, taint, secret-value, and data-flow checks without running the game. |
| `data`, `asset` | `build_data` | Pinned-build DB2 rows, effective hotfixed SQL tables, DBD relation graphs, and CASC assets. |
| `emulate` | `emulated` | Offline Lua 5.1 UI execution, scripted scenarios, and deterministic D3D11/WARP 2D screenshots. |
| `live` | `live_observed` | Real `Wow.exe` client behavior, protected UI, combat lockdown, and in-game rendering. |
| `publish` | `publish` | Local release plans, preflight checks, and recorded remote uploads or deletions. |

### Install and build

Lychee Dev Toolkit ships for `windows-amd64` (Windows x64).

#### npm (recommended for CLI and bundled skill)

Requires Node.js `>= 22.14.0`. The package verifies the native binary's SHA-256 digest before execution and bundles both `payload/skill/SKILL.md` and `payload/addon/`.

```powershell
npm install -g lycheedev
lycheedev describe
```

#### GitHub Releases

Download `lycheedev-<version>-windows-amd64.zip` and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/Follen/Lychee-Dev/releases), verify the archive hash, and add `lycheedev.exe` to your `PATH`.

#### Build from source

Requires Rust `1.99.0` (Edition 2024) on Windows x64.

```powershell
cargo build --workspace
.\target\debug\lycheedev.exe describe
```

To install onto your `PATH`:

```powershell
cargo install --path crates/lychee-cli --locked
```

#### Cargo feature flags

Default features are `["publish", "emulate-gui"]`.

| Feature configuration | Included domains |
| --- | --- |
| default | `describe`, `products`, `cache`, `source`, `data`, `asset`, `live`, `publish`, `emulate` (D3D11/WARP rendering + Win32 GUI window and audio) |
| `--no-default-features` | Core CLI (`describe`, `products`, `cache`, `source`, `data`, `asset`, `live`) |
| `--no-default-features --features publish` | Core CLI plus multi-platform addon publishing |
| `--no-default-features --features emulate` | Core CLI plus headless offline UI emulation |
| `--no-default-features --features emulate-render` | Core CLI plus headless emulation and D3D11/WARP screenshot rendering |
| `--no-default-features --features emulate-gui` | Core CLI plus headed Win32 emulation workbench, hot-reload watch, frame stack overlay, and audio |

### Capabilities

| Command group | Subcommands | Summary |
| --- | --- | --- |
| `describe` | `describe [command]` | Inspect the command catalog, CLI flags, JSON Schemas, file schemas, and examples. |
| `products` | `products [--resolve <alias>]` | List the 6 publishing products or resolve an alias to canonical ID, folder, CDN code, and interfaces. |
| `source` | `sync`, `build`, `query`, `inspect`, `refs`, `context`, `diff`, `validate`, `export-defs` | Index pinned Blizzard UI and local addon Lua/XML/TOC trees into `.lycsrc` snapshots, search symbols, diff channels, run static API/taint/flow validation, and export Lua definitions. |
| `data` | `build-info`, `listfile`, `db2`, `sql`, `graph`, `online-hotfix` | Auto-discover local WoW installations or query Blizzard CDN builds, decode DB2 tables with managed DBD schemas and TACT keys, run bounded DataFusion SQL (including `effective.*` hotfixed tables), traverse foreign-key graphs, and fetch remote hotfixes. |
| `asset` | `export` | Export BLP2 textures (PNG, WebP, and other image formats) or VP9 video frames from local or CDN CASC storage, enforcing output paths outside game installations. |
| `emulate` | `prepare`, `run`, `start`, `apply`, `inspect`, `screenshot`, `visual-diff`, `import`, `stop` | Run addons offline in a Lua 5.1 UI runtime with optional headed Win32 window, read-only `--import-wtf` loading, isolated `--saved-vars`, scripted `A_Admin` scenarios, deterministic D3D11/WARP screenshots, and ROI visual diffs. |
| `live` | `doctor`, `status`, `reload`, `exec`, `recover` | Install or repair the managed in-game Lua workbench addon, bind to a specific `Wow.exe` process, execute Lua probes or reloads with journaled intent, and recover uncertain transactions without re-sending input. |
| `publish` | `plan`, `preflight`, `backup-pack`, `catalog`, `run`, `status`, `delete`, `sweep`, `auth-login`, `auth-list`, `auth-status`, `auth-logout` | Plan, preflight, publish, verify, and clean up addon releases across `curseforge`, `blackbox`, `dd`, `newbee`, and `modus` using durable local journals and QR-code or token sessions. |
| `cache` | `status`, `clean`, `prune` | Inspect managed cache sizes and pinned roots, clear individual scopes, or prune unreachable snapshot and CDN objects. |

#### In-game Lua workbench addon (`/dev`)

The `addon/` directory contains the companion `Lychee Dev` addon with a single multi-flavor TOC covering all 6 live products. Install and verify it through `lycheedev live doctor --installation <path> --fix`. Open it in-game with `/dev` for Run, Object Inspector, Function Trace, Diagnostics, Event Monitor, Automation, Export Records, and About views.

### Supported products and channels

Publishing commands accept the 6 live products below. `source`, `data`, `asset`, and `emulate` accept all 12 channels (these 6 products plus 6 PTR and Beta channels).

| Product ID | Client folder | CDN code | Accepted aliases |
| --- | --- | --- | --- |
| `retail` | `_retail_` | `wow` | `正式服`, `零售服`, `国服正式服`, `retail`, `_retail_` |
| `classic` | `_classic_` | `wow_classic` | `怀旧服`, `大灾变`, `熊猫人`, `熊猫人服`, `mop`, `classic`, `_classic_` |
| `classic-era` | `_classic_era_` | `wow_classic_era` | `60永久怀旧`, `永久60`, `经典旧世`, `60怀旧`, `classic-era`, `_classic_era_` |
| `titan` | `_classic_titan_` | `wow_classic_titan` | `泰坦重铸`, `时光服`, `国服时光`, `wlk`, `wotlk`, `Titan Reforge`, `titan`, `_classic_titan_` |
| `forever` | `_forever_` | `wowf` | `无限服`, `国服无限服`, `forever`, `wowf`, `_forever_` |
| `anniversary` | `_anniversary_` | `wow_anniversary` | `周年服`, `20周年服`, `tbc`, `anniversary`, `_anniversary_` |

Additional test channels for `source`, `data`, `asset`, and `emulate`: `ptr` (`_ptr_`), `ptr2` (`_xptr_`), `beta` (`_beta_`), `classic-ptr` (`_classic_ptr_`), `forever-ptr` (`_classic_beta_`, CDN `wow_classic_beta`, aliases `forever ptr`, `forever_ptr`, `无限服ptr`), and `classic-era-ptr` (`_classic_era_ptr_`).

### Common workflows

```powershell
# Inspect commands, schemas, and product aliases
lycheedev describe
lycheedev describe data sql
lycheedev products --resolve 时光服

# Pinned UI source and static addon validation
lycheedev source sync --product retail
lycheedev source context --product retail C_Spell.GetSpellInfo
lycheedev source diff --from classic --to retail --filter C_Spell --change added
lycheedev source validate --addon ./MyAddon --product retail --flow
lycheedev source export-defs --product retail --output ./defs

# Local and CDN game data (DB2, SQL, relation graph, hotfixes)
lycheedev data build-info --product ptr --cdn=us
lycheedev data db2 --product retail SpellName --limit 10
lycheedev data sql --product retail --hotfix "SELECT ID, Name_lang FROM effective.ChrClasses LIMIT 5"
lycheedev data graph --product retail --table SpellName --id 133 --depth 1
lycheedev data online-hotfix SpellName --build 1.60.1.71346 --locale enUS --decode

# Replay a historical CDN build using keys from `data build-info`
lycheedev data db2 --cdn=us --cdn-product wowt --build-key <hex> --cdn-key <hex> SpellName --limit 5

# Export textures outside game directories
lycheedev asset export --product retail --path interface/icons/inv_misc_questionmark.blp --output icon.png

# Offline Windows 2D UI emulation (non-mutating run, headed workbench, deterministic screenshots)
lycheedev emulate run --addon ./addon --channel retail --viewport 2560x1440 --ui-scale 1.0 --slash /dev
lycheedev emulate start --addon ./addon --headed --watch --fstack --audio --import-wtf "D:/Game/World of Warcraft/_retail_/WTF" --saved-vars ./sandbox/saved --scenario raid-demo
lycheedev emulate screenshot --addon ./addon --slash /dev --out ./dev.png
lycheedev emulate visual-diff --reference ./ref.png --candidate ./cand.png --heatmap ./diff.png

# Live v2 workbench and addon publishing
lycheedev live doctor --installation "D:/Game/World of Warcraft/_retail_"
lycheedev publish plan --request release.json
lycheedev publish backup-pack --platform dd --product forever --scan-only
```

### Storage, offline mode, and cache

On Windows, `LYCHEEDEV_HOME` defaults to `%LOCALAPPDATA%\lycheedev`.

- `cache/` holds rebuildable downloads and indexes: compiled `.lycsrc` snapshots, bare UI source mirrors, hash-verified CDN objects, listfile data, DBD schemas, TACT keys, and emulator caches.
- `state/live/`, `state/publish/`, and `state/emulate/` store session descriptors and durable journals outside game installation directories.

Environment overrides:

| Variable | Purpose |
| --- | --- |
| `LYCHEEDEV_HOME` | Override root data and state directory. |
| `LYCHEEDEV_CACHE_DIR` | Store rebuildable caches in a separate directory. |
| `LYCHEEDEV_WOW_ROOT` | Explicit World of Warcraft root directory for local discovery. |
| `LYCHEEDEV_SOURCE_MIRROR` | Use an existing bare Git mirror for UI source queries. |
| `LYCHEEDEV_LISTFILE` | Explicit local listfile CSV path. |
| `LYCHEEDEV_DBD_DIR` | Explicit local DBD schema directory. |
| `LYCHEEDEV_TACT_KEYS` | Explicit `WoW.txt` or JSON TACT key file. |
| `LYCHEEDEV_OFFLINE=1` | Keep execution strictly offline without network requests. |

Use `--no-daemon` on any command to bypass the local read-only background daemon and run directly in-process.

Manage cached data with:

```powershell
lycheedev cache status
lycheedev cache prune
lycheedev cache clean --scope dbd
```

Available `--scope` values: `cdn`, `snapshots`, `mirrors`, `dbd`, `listfile`, `tact`, `emulate`, `wago`, and `all`. Cleaning `cdn` preserves routing metadata.

### Repository layout

| Path | Role |
| --- | --- |
| `crates/lychee-core` | Shared envelopes, exit codes, product and channel catalog, path safety guards. |
| `crates/lychee-wow-lua` | Lua/XML/TOC parser and static API, taint, secret-value, and data-flow analyzer. |
| `crates/lychee-source` | Bare Git source store, `.lycsrc` snapshot index, search, diff, and definition export. |
| `crates/lychee-data` | CASC, TACT, CDN, DB2, DBD, hotfix, DataFusion SQL, relation graph, and BLP2/VP9 asset engine. |
| `crates/lychee-lua-vm` | Isolated Lua 5.1 virtual machine with per-state cancellation and instruction watchdogs. |
| `crates/lychee-emulate` | Offline WoW UI widget tree, XML/TOC loader, C API bindings, input dispatch, and 2D scene emitter. |
| `crates/lychee-emulate-win` | Native Win32 window, Direct3D 11/WARP renderer, DirectWrite text shaping, and audio backend. |
| `crates/lychee-live` | Managed addon installer, process binding, slot mailbox protocol, and crash-safe Live v2 journal. |
| `crates/lychee-publish` | Transactional multi-platform publishing engine (`curseforge`, `blackbox`, `dd`, `newbee`, `modus`). |
| `crates/lychee-cli` | `lycheedev` binary, command contracts, JSON Schema generation, and local read-only daemon. |
| `addon/` | In-game `Lychee Dev` Lua workbench addon (`/dev`). |
| `packages/npm/lycheedev/` | npm distribution wrapper with SHA-256 binary integrity checks. |
| `skills/lycheedev/` | Bundled AI agent skill (`SKILL.md`). |
| `formal/` | TLA+ formal specifications verified with TLC and negative mutation proofs via `scripts/verify-formal.ps1`. |

### License

Lychee Dev Toolkit is licensed under the GNU Affero General Public License v3.0 (`AGPL-3.0-only`). See [LICENSE](LICENSE) for the full license text.

---

## 简体中文

Lychee Dev Toolkit 是面向《魔兽世界》插件开发的原生 Windows x64 Rust CLI（`lycheedev`）与游戏内 Lua 工作台插件（`/dev`）。单个可执行文件覆盖六类工作流：固定版本的官方 UI 源码索引与静态校验、本地与 CDN 游戏数据查询（DB2、SQL、关系图、热修）、贴图与视频资源导出、Windows 离线 2D UI 仿真、实机客户端 Live v2 工作台交互，以及多平台插件发布。

所有 CLI 命令均向 `stdout` 输出统一结构的 `lycheedev.result.v2` JSON 信封，使用固定退出码集合，并通过 `lycheedev describe` 直接暴露机器可读的 JSON Schema。无论开发者还是 AI Agent，都可以直接向已安装的二进制自检能力，无需猜测参数。

### AI Agent 快速接入

将已安装的 `lycheedev` 二进制作为命令、参数、区服别名与 Schema 的唯一权威来源。仓库内的 [skills/lycheedev/SKILL.md](skills/lycheedev/SKILL.md)（npm 安装包内位于 `payload/skill/SKILL.md`）提供了可直接加载的 Agent Skill。

1. 运行 `lycheedev describe`，获取当前构建包含的全部命令路径、退出码和产品别名表。
2. 运行 `lycheedev describe <命令组> <子命令>`，读取精简的 CLI 参数说明、输入输出 Schema、文件 Schema 以及两条可执行示例；需要完整的 `Envelope` 展开 Schema 时加 `--full`。
3. 运行 `lycheedev products --resolve <别名>` 将口语区服名（如 `正式服`、`时光服`、`无限服`、`周年服`）归一化为标准产品 ID，或直接传入 `--product`。
4. 解析 `stdout` 中的 `schema`、`ok`、`exit_code`、`data`、`error`、`hints` 和 `meta` 字段。参数出错时按 `hints` 修正；报告结论时保留覆盖率与截断字段（`gap_summary`、`truncated`、`unknown_count`）。

#### 输出信封格式（`lycheedev.result.v2`）

```json
{
  "schema": "lycheedev.result.v2",
  "ok": true,
  "exit_code": 0,
  "data": {},
  "error": null,
  "hints": [],
  "meta": {
    "command": "products"
  }
}
```

#### 退出码约定

| 退出码 | 名称 | 含义 |
| --- | --- | --- |
| `0` | `Complete` | 命令执行完成。 |
| `2` | `InvalidArgs` | 参数无效、缺少必填参数，或命令与产品别名无法识别。 |
| `3` | `CapabilityOrEnv` | 本地运行环境缺失、平台不支持，或所需运行时能力不可用。 |
| `4` | `InvalidInputOrProtocol` | 输入文件格式错误、会话版本号过期，或协议不匹配。 |
| `5` | `ExternalOrBusinessFailure` | 外部平台接口错误、静态校验不通过，或业务规则拒绝。 |
| `6` | `Pending` | 操作已提交，正在等待远端平台或游戏客户端完成。 |
| `7` | `Cancelled` | 操作已取消。 |
| `8` | `Internal` | 未预期的内部错误。 |

#### 证据域边界

不同命令返回的证据域互相独立。不要把静态分析或离线仿真结果当作真实 `Wow.exe` 的实机运行结论。

| 命令域 | `evidence_kind` | 证据覆盖范围 |
| --- | --- | --- |
| `source` | `static` | 跨版本 API 签名、符号引用、版本差异、污染传播、秘密值与数据流静态检查，无需游戏客户端。 |
| `data`、`asset` | `build_data` | 指定客户端构建下的 DB2 记录、合并热修后的 SQL 视图、DBD 外键关系图以及 CASC 资源文件。 |
| `emulate` | `emulated` | 离线 Lua 5.1 UI 运行时、脚本化场景以及可复现的 D3D11/WARP 2D 截图。 |
| `live` | `live_observed` | 真实 `Wow.exe` 客户端内的行为、受保护 UI、战斗锁定与实机渲染表现。 |
| `publish` | `publish` | 本地发布计划、只读预检，以及带持久化日志的远端发布与删除回查结果。 |

### 安装与构建

Lychee Dev Toolkit 当前提供 `windows-amd64`（Windows x64）原生发行版。

#### 通过 npm 安装（推荐）

需要 Node.js `>= 22.14.0`。启动器会在运行前校验原生二进制的 SHA-256 哈希，安装包同时附带 `payload/skill/SKILL.md` 与 `payload/addon/`。

```powershell
npm install -g lycheedev
lycheedev describe
```

#### 通过 GitHub Releases 下载

从 [GitHub Releases](https://github.com/Follen/Lychee-Dev/releases) 下载 `lycheedev-<version>-windows-amd64.zip` 与 `SHA256SUMS.txt`，校验压缩包哈希后将 `lycheedev.exe` 加入 `PATH`。

#### 从源码构建

需要 Windows x64 上的 Rust `1.99.0`（Edition 2024）。

```powershell
cargo build --workspace
.\target\debug\lycheedev.exe describe
```

安装到本地 `PATH`：

```powershell
cargo install --path crates/lychee-cli --locked
```

#### Cargo 特性开关

默认启用的特性为 `["publish", "emulate-gui"]`。

| 特性组合 | 包含的能力 |
| --- | --- |
| 默认特性 | `describe`、`products`、`cache`、`source`、`data`、`asset`、`live`、`publish`、`emulate`（含 D3D11/WARP 渲染、Win32 窗口和音频） |
| `--no-default-features` | 核心 CLI（`describe`、`products`、`cache`、`source`、`data`、`asset`、`live`） |
| `--no-default-features --features publish` | 核心 CLI + 多平台插件发布 |
| `--no-default-features --features emulate` | 核心 CLI + 无头离线 UI 仿真 |
| `--no-default-features --features emulate-render` | 核心 CLI + 无头仿真 + D3D11/WARP 离屏截图 |
| `--no-default-features --features emulate-gui` | 核心 CLI + 有头 Win32 仿真工作台、文件监听热重载、框体栈叠加层与音频 |

### 核心能力

| 命令组 | 子命令 | 说明 |
| --- | --- | --- |
| `describe` | `describe [command]` | 查看命令目录、CLI 参数定义、JSON Schema、输入文件 Schema 与示例。 |
| `products` | `products [--resolve <别名>]` | 列出 6 个正式发行产品，或将中文/英文别名解析为标准 ID、目录名、CDN 代号与接口号。 |
| `source` | `sync`、`build`、`query`、`inspect`、`refs`、`context`、`diff`、`validate`、`export-defs` | 将固定版本的官方 UI 与本地插件 Lua/XML/TOC 源码编译为 `.lycsrc` 快照，支持符号检索、引用追踪、跨版本 Diff、API/污染/数据流静态校验以及 Lua 类型定义导出。 |
| `data` | `build-info`、`listfile`、`db2`、`sql`、`graph`、`online-hotfix` | 自动发现本地魔兽安装或直连暴雪 CDN，结合托管 DBD Schema 与 TACT 密钥解码 DB2，支持 DataFusion 只读 SQL（含 `effective.*` 热修生效视图）、外键关系图遍历以及在线热修查询。 |
| `asset` | `export` | 从本地或 CDN 的 CASC 存储导出 BLP2 贴图（PNG、WebP 等格式）或 VP9 视频帧，并强制阻止向游戏安装目录内写入输出文件。 |
| `emulate` | `prepare`、`run`、`start`、`apply`、`inspect`、`screenshot`、`visual-diff`、`import`、`stop` | 在离线 Lua 5.1 UI 运行时中加载并运行插件，支持有头 Win32 窗口、只读 `--import-wtf` 导入、沙箱 `--saved-vars`、脚本化 `A_Admin` 场景、确定性 D3D11/WARP 截图与分区域像素对比。 |
| `live` | `doctor`、`status`、`reload`、`exec`、`recover` | 安装或修复托管的游戏内工作台插件，绑定到指定 `Wow.exe` 进程，通过持久化操作日志发送 Lua 探测与重载指令，并支持在不重复发送输入的前提下恢复状态未明的操作。 |
| `publish` | `plan`、`preflight`、`backup-pack`、`catalog`、`run`、`status`、`delete`、`sweep`、`auth-login`、`auth-list`、`auth-status`、`auth-logout` | 面向 CurseForge（`curseforge`）、小黑盒（`blackbox`）、网易 DD（`dd`）、新手盒子（`newbee`）与 ModUs（`modus`）执行本地计划校验、只读预检、备份打包、持久化发布、回查、清理以及扫码或令牌会话管理。 |
| `cache` | `status`、`clean`、`prune` | 查看托管缓存占用与活跃根引用，按作用域清理缓存，或回收不可达的快照与 CDN 对象。 |

#### 游戏内 Lua 工作台插件（`/dev`）

`addon/` 目录包含配套的 `Lychee Dev` 游戏内插件，通过单一多版本 TOC 覆盖全部 6 条正式产品线。可使用 `lycheedev live doctor --installation <安装路径> --fix` 完成受控安装与校验。在游戏内输入 `/dev` 打开工作台，包含代码执行、对象检查器、函数追踪、诊断信息、事件监视、自动化记录、导出记录与关于页面。

### 支持的产品线与频道

`publish` 命令使用下表中的 6 个正式发行产品；`source`、`data`、`asset` 与 `emulate` 支持全部 12 个频道（下表 6 个正式产品 + 6 个测试频道）。

| 产品 ID | 客户端目录 | CDN 代号 | 支持的别名 |
| --- | --- | --- | --- |
| `retail` | `_retail_` | `wow` | `正式服`、`零售服`、`国服正式服`、`retail`、`_retail_` |
| `classic` | `_classic_` | `wow_classic` | `怀旧服`、`大灾变`、`熊猫人`、`熊猫人服`、`mop`、`classic`、`_classic_` |
| `classic-era` | `_classic_era_` | `wow_classic_era` | `60永久怀旧`、`永久60`、`经典旧世`、`60怀旧`、`classic-era`、`_classic_era_` |
| `titan` | `_classic_titan_` | `wow_classic_titan` | `泰坦重铸`、`时光服`、`国服时光`、`wlk`、`wotlk`、`Titan Reforge`、`titan`、`_classic_titan_` |
| `forever` | `_forever_` | `wowf` | `无限服`、`国服无限服`、`forever`、`wowf`、`_forever_` |
| `anniversary` | `_anniversary_` | `wow_anniversary` | `周年服`、`20周年服`、`tbc`、`anniversary`、`_anniversary_` |

`source`、`data`、`asset` 与 `emulate` 额外支持的 6 个测试频道：`ptr`（`_ptr_`）、`ptr2`（`_xptr_`）、`beta`（`_beta_`）、`classic-ptr`（`_classic_ptr_`）、`forever-ptr`（`_classic_beta_`，CDN `wow_classic_beta`，别名 `forever ptr`、`forever_ptr`、`无限服ptr`、`国服无限服ptr`、`无限服测试服`）、`classic-era-ptr`（`_classic_era_ptr_`）。

### 常用工作流示例

```powershell
# 自检命令目录、参数 Schema 与中文别名解析
lycheedev describe
lycheedev describe data sql
lycheedev products --resolve 时光服

# 官方 UI 源码检索、跨版本 Diff 与插件静态校验
lycheedev source sync --product 正式服
lycheedev source context --product 正式服 C_Spell.GetSpellInfo
lycheedev source diff --from classic --to retail --filter C_Spell --change added
lycheedev source validate --addon ./MyAddon --product 正式服 --flow
lycheedev source export-defs --product 正式服 --output ./defs

# 本地与 CDN 游戏数据查询（DB2、SQL、外键关系图、在线热修）
lycheedev data build-info --product ptr --cdn=us
lycheedev data db2 --product 正式服 SpellName --limit 10
lycheedev data sql --product 正式服 --hotfix "SELECT ID, Name_lang FROM effective.ChrClasses LIMIT 5"
lycheedev data graph --product 正式服 --table SpellName --id 133 --depth 1
lycheedev data online-hotfix SpellName --build 1.60.1.71346 --locale enUS --decode

# 使用 `data build-info` 返回的密钥回放历史 CDN 构建
lycheedev data db2 --cdn=us --cdn-product wowt --build-key <hex> --cdn-key <hex> SpellName --limit 5

# 导出游戏资源到游戏目录之外的安全路径
lycheedev asset export --product 正式服 --path interface/icons/inv_misc_questionmark.blp --output icon.png

# Windows 离线 2D UI 仿真（只读单次运行、有头工作台、确定性截图与像素对比）
lycheedev emulate run --addon ./addon --channel retail --viewport 2560x1440 --ui-scale 1.0 --slash /dev
lycheedev emulate start --addon ./addon --headed --watch --fstack --audio --import-wtf "D:/Game/World of Warcraft/_retail_/WTF" --saved-vars ./sandbox/saved --scenario raid-demo
lycheedev emulate screenshot --addon ./addon --slash /dev --out ./dev.png
lycheedev emulate visual-diff --reference ./ref.png --candidate ./cand.png --heatmap ./diff.png

# 实机工作台诊断与插件发布计划
lycheedev live doctor --installation "D:/Game/World of Warcraft/_retail_"
lycheedev publish plan --request release.json
lycheedev publish backup-pack --platform dd --product 无限服 --scan-only
```

### 本地存储、离线模式与缓存管理

在 Windows 上，`LYCHEEDEV_HOME` 默认位于 `%LOCALAPPDATA%\lycheedev`。

- `cache/` 保存可重建的下载物与索引：编译后的 `.lycsrc` 源码快照、官方 UI 裸 Git 镜像、哈希校验的 CDN 对象、listfile、DBD 表定义、TACT 密钥以及仿真缓存。
- `state/live/`、`state/publish/` 与 `state/emulate/` 将实机会话、发布日志与仿真状态独立保存在游戏安装目录之外。

常用环境变量覆盖：

| 环境变量 | 用途 |
| --- | --- |
| `LYCHEEDEV_HOME` | 指定根目录（包含缓存与状态目录）。 |
| `LYCHEEDEV_CACHE_DIR` | 将可重建缓存独立存放到其他路径。 |
| `LYCHEEDEV_WOW_ROOT` | 显式指定本地魔兽世界安装根目录。 |
| `LYCHEEDEV_SOURCE_MIRROR` | 指向已有的官方 UI 源码裸 Git 镜像目录。 |
| `LYCHEEDEV_LISTFILE` | 指定本地 listfile CSV 文件路径。 |
| `LYCHEEDEV_DBD_DIR` | 指定本地 DBD 表定义目录。 |
| `LYCHEEDEV_TACT_KEYS` | 指定本地 `WoW.txt` 或 JSON 格式 TACT 密钥文件。 |
| `LYCHEEDEV_OFFLINE=1` | 强制完全离线运行，禁止发起网络请求。 |

在任意命令中传入 `--no-daemon` 可绕过本地只读后台守护进程，直接在当前进程内执行。

缓存维护命令：

```powershell
lycheedev cache status
lycheedev cache prune
lycheedev cache clean --scope dbd
```

`--scope` 支持 `cdn`、`snapshots`、`mirrors`、`dbd`、`listfile`、`tact`、`emulate`、`wago` 与 `all`。清理 `cdn` 时会保留路由信息。

### 仓库结构

| 路径 | 职责 |
| --- | --- |
| `crates/lychee-core` | 共享 JSON 信封、退出码、产品与频道目录以及路径安全校验。 |
| `crates/lychee-wow-lua` | Lua/XML/TOC 解析器，以及 API、污染、秘密值与数据流静态分析器。 |
| `crates/lychee-source` | 裸 Git 源码仓管理、`.lycsrc` 快照索引、检索、Diff 与类型定义导出。 |
| `crates/lychee-data` | CASC、TACT、CDN、DB2、DBD、热修、DataFusion SQL、关系图与 BLP2/VP9 资源导出引擎。 |
| `crates/lychee-lua-vm` | 隔离的 Lua 5.1 虚拟机，支持单状态取消标记与指令看门狗。 |
| `crates/lychee-emulate` | 离线 WoW UI 控件树、XML/TOC 加载器、C API 绑定、输入分发与 2D 场景发射器。 |
| `crates/lychee-emulate-win` | 原生 Win32 窗口、Direct3D 11/WARP 渲染、DirectWrite 文本排版与音频后端。 |
| `crates/lychee-live` | 受控插件安装器、进程绑定、槽位信箱协议与崩溃安全的 Live v2 操作日志。 |
| `crates/lychee-publish` | 事务型多平台插件发布引擎（`curseforge`、`blackbox`、`dd`、`newbee`、`modus`）。 |
| `crates/lychee-cli` | `lycheedev` 命令行入口、命令契约注册、JSON Schema 生成与只读后台守护进程。 |
| `addon/` | 游戏内 `Lychee Dev` Lua 工作台插件（`/dev`）。 |
| `packages/npm/lycheedev/` | 带 SHA-256 二进制完整性校验的 npm 分发包。 |
| `skills/lycheedev/` | 随项目分发的 AI Agent Skill（`SKILL.md`）。 |
| `formal/` | TLA+ 形式化规约，可通过 `scripts/verify-formal.ps1` 运行 TLC 模型检验与负向变异证明。 |

### 许可证

Lychee Dev Toolkit 基于 GNU Affero General Public License v3.0（`AGPL-3.0-only`）开源。完整条款见 [LICENSE](LICENSE)。
