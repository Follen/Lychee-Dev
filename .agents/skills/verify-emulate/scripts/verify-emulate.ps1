#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateSet('doctor','arch-gates','drive-slice','drive-replay','drive-rurutia','drive-six-products','drive-headed-smoke','drive-visual-diff','cleanup')]
    [string]$Action,
    [string]$WorkDir = (Join-Path $env:TEMP 'lychee-emulate-verify-work'),
    [string]$ProofDir = (Join-Path $env:TEMP 'lychee-emulate-verify-proof'),
    [string]$Binary
)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..\..')).Path
if (!$Binary) {
    $Binary = Join-Path $repo 'target/release/lycheedev.exe'
    if (!(Test-Path -LiteralPath $Binary)) { $Binary = Join-Path $repo 'target/debug/lycheedev.exe' }
}
$Binary = (Resolve-Path -LiteralPath $Binary).Path
$work = [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetFullPath($WorkDir))
$proof = [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetFullPath($ProofDir))
$game = 'D:\Game\World of Warcraft'
$lychee = Join-Path $repo 'addon/Lychee Dev.toc'
$rurutia = Join-Path $game '_retail_/Interface/AddOns/RurutiaSuite/RurutiaSuite_Mainline.toc'
$sourceCache = $env:LYCHEEDEV_CACHE_DIR
if (!$sourceCache) {
    $sourceHome = $env:LYCHEEDEV_HOME ?? (Join-Path $env:LOCALAPPDATA 'lycheedev')
    $sourceCache = Join-Path $sourceHome 'cache'
}
function Within($path, $parent) {
    return $path -eq $parent -or $path.StartsWith(($parent.TrimEnd('\') + '\'), [StringComparison]::OrdinalIgnoreCase)
}
foreach ($path in $work,$proof) {
    for ($ancestor = [IO.DirectoryInfo]::new($path); $ancestor; $ancestor = $ancestor.Parent) {
        if ($ancestor.Exists -and ($ancestor.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "Linked output directory: $ancestor" }
        if ([IO.File]::Exists((Join-Path $ancestor.FullName '.build.info'))) { throw "Output in a game installation: $path" }
    }
}
if ((Within $proof $work) -or (Within $work $proof) -or (Within $repo $work) -or (Within $game $work) -or (Within $work $game)) {
    throw 'Use separate disposable work and durable proof directories.'
}
$marker = Join-Path $work '.verify-emulate'
if (Test-Path -LiteralPath $marker) {
    if ((Get-Content -Raw -LiteralPath $marker).Trim() -ne $work) { throw "Wrong verification owner at $work" }
} elseif ((Test-Path -LiteralPath $work) -and @(Get-ChildItem -Force -LiteralPath $work).Count) {
    throw "Existing nonempty work directory has no verification marker: $work"
} else {
    [IO.Directory]::CreateDirectory($work) | Out-Null
    Set-Content -LiteralPath $marker -Value $work
}
[IO.Directory]::CreateDirectory($proof) | Out-Null
$sessions = Join-Path $work 'sessions.txt'
$hostHome = Join-Path $work 'session-home'
$products = 'retail','forever','classic','titan','anniversary','classic-era'
$verifiedRS = 'local mw = RurutiaSuite.UISystem and RurutiaSuite.UISystem.mainWindow; local vp = mw and mw.contentViewport and mw.contentViewport.frame; local page = vp and ({vp:GetChildren()})[1]; local cr, cg, cb = ChatFrame1Background:GetVertexColor(); return RurutiaSuite.addonName == "RurutiaSuite" and RurutiaSuite.Bootstrap.initialized and RurutiaSuite.Launcher.initialized and RurutiaSuiteMainWindow:IsShown() and mw.currentPage ~= nil and page ~= nil and page:IsShown() and page:GetWidth() > 400 and page:GetHeight() > 300 and cr < 0.1 and cg < 0.1 and cb < 0.1 and ChatFrame1Background:GetAlpha() < 0.9 and A_Admin == nil'

function Check([bool]$condition, [string]$message) {
    if (!$condition) { throw $message }
}
function Save-Json($name, $value) {
    ConvertTo-Json -InputObject $value -Depth 50 | Set-Content -LiteralPath (Join-Path $proof $name)
}
function Invoke-Emu([string[]]$arguments, [string]$name, [string]$instance = $hostHome, [int]$expected = 0) {
    $previous = $env:LYCHEEDEV_HOME,$env:LYCHEEDEV_CACHE_DIR,$env:LYCHEEDEV_OFFLINE,$env:LYCHEEDEV_WOW_ROOT
    try {
        $env:LYCHEEDEV_HOME = $instance
        $env:LYCHEEDEV_CACHE_DIR = Join-Path $instance 'cache'
        $env:LYCHEEDEV_OFFLINE = '1'
        # Full FrameXML reads color tables and fonts from the installed client.
        $env:LYCHEEDEV_WOW_ROOT = if (Test-Path -LiteralPath "$instance/cache/gc-roots.json") { $game } else { '' }
        $raw = & $Binary emulate @arguments
        $code = $LASTEXITCODE
        if ($name) { $raw | Set-Content -LiteralPath (Join-Path $proof "$name.json") }
        $envelope = $raw | ConvertFrom-Json
        Check ($code -eq $expected -and $envelope.exit_code -eq $expected -and $envelope.ok -eq ($expected -eq 0)) "emulate $($arguments -join ' ') returned $code, expected $expected. $($envelope.error.message)"
        return $envelope.data
    } finally {
        $env:LYCHEEDEV_HOME,$env:LYCHEEDEV_CACHE_DIR,$env:LYCHEEDEV_OFFLINE,$env:LYCHEEDEV_WOW_ROOT = $previous
    }
}
function Copy-Bindings($instance, [string[]]$channels) {
    $cache = Join-Path $instance 'cache'
    $dest = [IO.Directory]::CreateDirectory((Join-Path $cache 'snapshots')).FullName
    $roots = Get-Content -LiteralPath (Join-Path $sourceCache 'gc-roots.json') -Raw | ConvertFrom-Json -AsHashtable
    # Copy mutable caches into the run. CASC and the addon are opened in place for reads.
    foreach ($dir in 'dbd','tact') {
        $target = [IO.Directory]::CreateDirectory((Join-Path $cache $dir)).FullName
        Get-ChildItem -File -LiteralPath (Join-Path $sourceCache $dir) | Copy-Item -Destination $target -Force
    }
    $list = [IO.Directory]::CreateDirectory((Join-Path $cache 'listfile')).FullName
    Copy-Item -LiteralPath (Join-Path $sourceCache 'listfile/db2-ids.json') -Destination $list -Force
    if ($instance -eq $hostHome) {
        Copy-Item -LiteralPath (Join-Path $sourceCache 'listfile/community-listfile.csv') -Destination $list -Force
    }
    $bindings = @{}
    foreach ($channel in $channels) {
        $key = "channel:$channel"
        $entry = $roots.snapshots[$key]
        Check ($entry -and $entry.file -match '^[\w-]+\.lycsrc$') "Missing or invalid local snapshot binding for $channel"
        Copy-Item -LiteralPath (Join-Path $sourceCache "snapshots/$($entry.file)") -Destination $dest -Force
        $bindings[$key] = $entry
    }
    @{ version=1; snapshots=$bindings } | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $cache 'gc-roots.json')
}
function Get-Inventory($instance) {
    $items = @(Get-ChildItem -LiteralPath $instance -Recurse -Force | Sort-Object FullName | ForEach-Object {
        [ordered]@{
            path = [IO.Path]::GetRelativePath($instance, $_.FullName)
            # NTFS may defer parent-directory timestamps after staging has finished.
            ticks = if (!$_.PSIsContainer) { $_.LastWriteTimeUtc.Ticks }
            sha256 = if (!$_.PSIsContainer) { (Get-FileHash -LiteralPath $_.FullName).Hash }
        }
    })
    return (ConvertTo-Json -InputObject $items -Compress)
}
function Invoke-ReadOnlyRun($instance, $name, $arguments) {
    [IO.Directory]::CreateDirectory($instance) | Out-Null
    $before = Get-Inventory $instance
    $watcher = [IO.FileSystemWatcher]::new($instance)
    $watcher.IncludeSubdirectories = $true
    $prefix = "emu-$([guid]::NewGuid())"
    try {
        foreach ($kind in 'Changed','Created','Deleted','Renamed','Error') {
            Register-ObjectEvent $watcher $kind -SourceIdentifier "$prefix-$kind" | Out-Null
        }
        $watcher.EnableRaisingEvents = $true
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $data = Invoke-Emu (@('run') + $arguments) $name $instance
        $clock.Stop()
        $after = Get-Inventory $instance
        Start-Sleep -Milliseconds 100
        if ($before -cne $after) {
            Save-Json "$name-inventory-before.json" (ConvertFrom-Json $before -NoEnumerate)
            Save-Json "$name-inventory-after.json" (ConvertFrom-Json $after -NoEnumerate)
        }
        $events = @(Get-Event | Where-Object SourceIdentifier -like "$prefix-*")
        $io = [ordered]@{ home=$instance; cache=(Join-Path $instance 'cache'); inventory_equal=($before -ceq $after); write_events=@($events | ForEach-Object { "$($_.SourceIdentifier): $($_.SourceEventArgs.FullPath)" }); initial_entries=@(ConvertFrom-Json $before).Count; elapsed_ms=$clock.ElapsedMilliseconds }
        Save-Json "$name-io.json" $io
        Check ($io.inventory_equal -and !$events.Count) "$name changed isolated home/cache. See $name-io.json."
        Check ($data.eval_result -ceq 'true' -and $data.lua_errors -is [array] -and $data.lua_errors.Count -eq 0) "$name failed addon evaluation or reported Lua errors"
        return [pscustomobject]@{ data=$data; elapsed_ms=$clock.ElapsedMilliseconds }
    } finally {
        $watcher.Dispose()
        Get-EventSubscriber | Where-Object SourceIdentifier -like "$prefix-*" | Unregister-Event
        Get-Event | Where-Object SourceIdentifier -like "$prefix-*" | Remove-Event
    }
}
. (Join-Path $PSScriptRoot 'session-drives.ps1')

switch ($Action) {
    doctor {
        $d = (Invoke-Emu @('inspect','--kind','doctor') 'doctor').payload
        Check ($d.render_enabled -and $d.gui_enabled) 'Release needs emulate-render and emulate-gui'
        foreach ($dll in 'd3dcompiler_47.dll','icu.dll','d3d10warp.dll') {
            Check ($d.runtime_checks.$dll -eq $true) "Missing System32 $dll"
        }
    }
    arch-gates {
        $results = @()
        $gates = 'emulate_c_api_is_rust_typed_per_family_with_zero_lua_files','emulate_legacy_wow_runtime_is_permanently_absent','emulate_zero_catch_unwind_and_forbidden_crates','emulate_crates_never_depend_on_lychee_live_or_enter_daemon','minimal_md_gate'
        $commands = @($gates | ForEach-Object { ,@('-p','lychee-cli','--test','contracts',$_,'--','--exact') })
        $commands += ,@('-p','lychee-emulate','--test','phase3_core_and_ace3')
        $commands += ,@('-p','lychee-emulate','--test','vertical_slice','atomic_hot_reload_keeps_previous_generation_intact_on_syntax_error','--','--exact')
        Push-Location $repo
        try {
            foreach ($params in $commands) {
                $log = (& cargo test @params 2>&1 | Out-String)
                $code = $LASTEXITCODE
                $results += @{ command="cargo test $($params -join ' ')"; exit_code=$code; output=$log }
                Save-Json 'arch-gates.json' $results
                Check ($code -eq 0 -and $log -match 'test result: ok\. [1-9]\d* passed') "Unexecuted or failing guard: $($params -join ' '). $log"
                if ($params -contains 'phase3_core_and_ace3') {
                    foreach ($guard in 'catalog_adds_data_and_events_without_fabricating_functions','rust_families_and_cached_stubs','ace_libraries_initialize_enable_save_and_dispatch','lod_loads_reentrantly_and_reports_failures') {
                        Check ($log.Contains("test $guard ... ok")) "Missing passing behavior test: $guard"
                    }
                }
            }
        } finally { Pop-Location }
        Test-LoaderBoundaries
    }
    drive-slice {
        Copy-Bindings $hostHome 'retail'
        Invoke-SessionDrive 'slice' $lychee
        Test-PixelFault
    }
    drive-visual-diff { Test-PixelFault }
    drive-replay {
        $results = @()
        foreach ($mode in 'empty','bound','warm') {
            $instance = Join-Path $work "replay-$mode"
            [IO.Directory]::CreateDirectory($instance) | Out-Null
            if ($mode -eq 'empty') { Check (!(Get-ChildItem -Force -LiteralPath $instance)) 'Cold replay home must be empty' }
            else { Copy-Bindings $instance 'retail' }
            if ($mode -eq 'warm') {
                $ready = Invoke-Emu @('prepare','--channel','retail') 'replay-prepare' $instance
                Check (@(Get-ChildItem -LiteralPath "$instance/cache/emulate" -Filter 'catalog-*.bin').Count -gt 0) 'Prepare did not create an API catalog'
            }
            for ($i=1; $i -le 3; $i++) {
                $r = Invoke-ReadOnlyRun $instance "replay-$mode-$i" @('--addon',$lychee,'--channel','retail','--viewport','2560x1440','--ui-scale','1.0','--slash','/dev','--eval',"LycheeDevInternal.Workbench.ShowPage('events') and A_Admin == nil",'--actions-json','[{"op":"set_unit_health","unit":"player","current":512000,"max":1000000},{"op":"step_frames","frames":12}]')
                $s = $r.data.status
                Check (($mode -eq 'empty' -and $s.boot_mode -eq 'offline_minimal') -or ($mode -ne 'empty' -and $s.boot_mode -eq 'full_game')) "Wrong replay boot mode for $mode"
                $results += [pscustomobject]@{ mode=$mode; boot=$s.boot_mode; world=$s.world_hash; scene=$s.scene_hash; trace=$s.event_trace_hash }
            }
        }
        Save-Json 'replay-3proc.json' $results
        foreach ($group in ($results | Group-Object boot)) {
            foreach ($field in 'world','scene','trace') {
                $values = @($group.Group.$field | Select-Object -Unique)
                Check ($values.Count -eq 1 -and $values[0]) "$($group.Name) diverged on $field"
            }
        }
    }
    drive-rurutia {
        Check (Test-Path -LiteralPath $rurutia) "RurutiaSuite verification needs $rurutia"
        $instance = Join-Path $work 'rurutia-run'
        Copy-Bindings $instance 'retail'
        $r = Invoke-ReadOnlyRun $instance 'rurutia-run' @('--channel','retail','--addon',$rurutia,'--slash','/rs','--frames','4','--eval',$verifiedRS)
        Check ($r.data.status.boot_mode -eq 'full_game' -and $r.data.snapshot_commit) 'RurutiaSuite did not boot the bound retail UI'
        Copy-Bindings $hostHome 'retail'
        Invoke-SessionDrive 'rurutia' $rurutia
    }
    drive-six-products {
        $instance = Join-Path $work 'six-products'
        Copy-Bindings $instance $products
        $results = foreach ($product in $products) {
            $r = Invoke-ReadOnlyRun $instance "product-$product" @('--channel',$product,'--frames','2','--eval','UIParent ~= nil and A_Admin == nil')
            Check ($r.data.status.boot_mode -eq 'full_game' -and $r.data.snapshot_commit -and $r.data.status.blizzard_addons_loaded -gt 0) "No bound Base UI for $product"
            [ordered]@{ product=$product; snapshot=$r.data.snapshot_commit; boot=$r.data.status.boot_mode; elapsed_ms=$r.elapsed_ms; eval_result=$r.data.eval_result; lua_errors=$r.data.lua_errors }
        }
        Save-Json 'six-products.json' $results
    }
    drive-headed-smoke {
        Copy-Bindings $hostHome 'retail'
        Invoke-SessionDrive 'headed-lychee' $lychee -Headed
        Invoke-SessionDrive 'headed-rurutia' $rurutia -Headed
    }
    cleanup {
        if (Test-Path -LiteralPath $sessions) {
            foreach ($sid in (Get-Content -LiteralPath $sessions | Select-Object -Unique)) {
                if (Test-Path -LiteralPath "$hostHome/state/emulate/$sid.json") {
                    $null = Invoke-Emu @('stop','--session',$sid) "cleanup-$sid"
                }
            }
        }
        Check ((Resolve-Path -LiteralPath $work).Path -eq $work -and (Get-Content -Raw -LiteralPath $marker).Trim() -eq $work) 'Wrong cleanup path'
        Remove-Item -LiteralPath $work -Recurse -Force
        Check (!(Test-Path -LiteralPath $work) -and (Test-Path -LiteralPath $proof)) 'Cleanup postcondition failed'
    }
}
Write-Host "PASS $Action ($proof)"
