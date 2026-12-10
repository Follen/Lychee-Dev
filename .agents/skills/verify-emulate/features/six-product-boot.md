# Six bound Base UI products

Boot each product directly with its own installed data and bound source archive.

## Sub-features

Retail, forever, classic, titan, anniversary and classic-era. Record each snapshot commit and process elapsed time.

## How to get to it (user POV)

Run `emulate run --channel <product> --frames 2 --eval "UIParent ~= nil and A_Admin == nil"`. This journey uses only the Base UI.

## Driving it with verify-emulate.ps1

Use `& $driver drive-six-products @params`. Expect six entries in `six-products.json`, each with a nonempty commit, `full_game`, true evaluation and an empty Lua error array. The corresponding product envelope records the loaded Blizzard addon count.

## Gotchas

An unbound snapshot can select offline minimal boot. The driver requires a real binding and a full boot per channel. Wall-clock times depend on local CASC caches and concurrent activity.
