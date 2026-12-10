# WARP rendering and visual diff

Check the CLI's image output against another capture of the same session and an intentionally damaged candidate.

## Sub-features

PNG and companion manifest at 2560×1440 and UI scale 1, comparable pixels, explicit positive and negative results.

## How to get to it (user POV)

Capture two images with `emulate screenshot --session <id> --adapter warp --out <path>`. Compare them with `emulate visual-diff`.

## Driving it with verify-emulate.ps1

Use `& $driver drive-slice @params`. Expect `visual-diff-pass.json` to pass and `visual-diff-fault.json` to report comparable images, different pixels and a failed comparison after a 120×120 red patch. To repeat the negative case alone use `drive-visual-diff` with the same proof directory.

## Gotchas

Keep candidate metadata compatible, otherwise an incomparable pair can mimic a rejected defect. Use output paths outside installed game roots.
