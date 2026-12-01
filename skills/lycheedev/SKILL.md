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
2. Run `lycheedev describe <command path>` for the input and output schemas,
   side effects, implementation status, and examples.
3. Resolve colloquial server names through the products command. Carry the
   returned product ID into later commands.
4. Use the command's schema and examples to assemble its arguments. If a command
   is marked unimplemented, report the missing capability.
5. Read the JSON result and the process exit status. Use returned hints to
   correct invalid arguments. Preserve any partial coverage in your report.

## Products

Use these aliases to interpret the user's request. Verify the selected product
through the CLI before using a client folder, source ref or CDN key.

<!-- product-aliases:start -->
| Product | Aliases |
| --- | --- |
| `retail` | 正式服, 零售服, `retail`, `_retail_` |
| `classic` | 怀旧服, 大灾变, 熊猫人, `classic`, `_classic_` |
| `classic-era` | 60永久怀旧, 永久60, 经典旧世, `classic-era`, `_classic_era_` |
| `titan` | 泰坦重铸, 时光服, Titan Reforge, `titan`, `_classic_titan_` |
| `forever` | 无限服, 国服无限服, `forever`, `wowf`, `_forever_` |
| `anniversary` | 周年服, 20周年服, `anniversary`, `_anniversary_` |
<!-- product-aliases:end -->

## Safety boundaries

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
