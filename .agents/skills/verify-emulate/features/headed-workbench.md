# Native headed workbenches

Operate both addon windows inside the native Win32 workbench and capture the currently running host.

## Sub-features

Real Win32 canvas, `/dev` Events, `/rs` and the minimap launcher, WARP readback, native Escape, host shutdown.

## How to get to it (user POV)

Use `emulate start --headed --viewport 2560x1440 --addon <toc>`. Open the addon, inspect the visible page, press Escape and stop the session.

## Driving it with verify-emulate.ps1

Use `& $driver drive-headed-smoke @params`. Check each `headed-*-start.json`, `-window.json`, `-escape.json` and `-stop.json`. After 65 virtual frames the live retail channel must still exclude the PTR feedback addon, and both Lua error counts and unresolved textures must be zero. The visible canvas must belong to the launched PID, Escape must hide the named addon frame, and the host must exit. `headed-lychee.png` and `headed-rurutia.png` are captured through that host's Named Pipe before Escape.

## Gotchas

Use an interactive desktop with GUI support. A one-shot screenshot from a separate session cannot establish what the running headed host contains.
