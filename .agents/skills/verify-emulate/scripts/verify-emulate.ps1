#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateSet('doctor','arch-gates','drive-slice','drive-replay','drive-rurutia','drive-six-products','drive-render-pipeline','drive-wave4-ux','drive-headed-smoke','drive-visual-diff','cleanup')]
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
    drive-render-pipeline {
        $instance = Join-Path $work 'render-pipeline'
        Copy-Bindings $instance $products
        $pipeEval = @'
local f = CreateFrame("Frame", "VerifyRenderPipelineFrame", UIParent)
f:SetSize(64, 64)
f:SetPoint("TOPLEFT", 16, -16)
local t = f:CreateTexture(nil, "ARTWORK")
t:SetAllPoints()
t:SetTexture(134400, "MIRROR", "CLAMPTOWHITE", "NEAREST")
t:SetTexelSnappingBias(0.75)
t:SetDesaturated(true)
t:SetVertexColor(0, 1, 0, 1)
t:SetBlendMode("ADD")
local m1 = f:CreateMaskTexture(); m1:SetAllPoints(); m1:SetTexture(134400, "REPEAT", "CLAMP")
local m2 = f:CreateMaskTexture(); m2:SetAllPoints(); m2:SetTexture(134400, "CLAMPTOBLACK", "MIRROR")
local m3 = f:CreateMaskTexture(); m3:SetAllPoints(); m3:SetTexture(134400); m3:SetTextureSliceMargins(8, 8, 8, 8)
t:AddMaskTexture(m1); t:AddMaskTexture(m2); t:AddMaskTexture(m3)
local fs = f:CreateFontString(nil, "OVERLAY")
fs:SetPoint("CENTER")
fs:SetFont("Fonts\\FRIZQT__.TTF", 14, "OUTLINE, MONOCHROME, SLUG")
fs:SetText("RenderPipe")
local defC, defB, defG = GetCVar("contrast"), GetCVar("brightness"), GetCVar("gamma")
SetCVar("contrast", "75"); SetCVar("brightness", "60"); SetCVar("gamma", "1.6")
SetCVar("colorblindSimulator", "1"); SetCVar("colorblindWeaknessFactor", "0.8")
return tonumber(defC) == 50 and tonumber(defB) == 50 and tonumber(defG) == 1
    and tonumber(GetCVar("contrast")) == 75 and tonumber(GetCVar("colorblindSimulator")) == 1
    and t:GetNumMaskTextures() == 3 and A_Admin == nil
'@
        $results = foreach ($product in $products) {
            $r = Invoke-ReadOnlyRun $instance "render-pipe-$product" @('--channel',$product,'--frames','2','--eval',$pipeEval)
            Check ($r.data.status.boot_mode -eq 'full_game' -and $r.data.snapshot_commit -and $r.data.status.blizzard_addons_loaded -gt 0) "No bound Base UI for render pipeline on $product"
            [ordered]@{ product=$product; snapshot=$r.data.snapshot_commit; boot=$r.data.status.boot_mode; elapsed_ms=$r.elapsed_ms; eval_result=$r.data.eval_result; lua_errors=$r.data.lua_errors }
        }
        Save-Json 'render-pipeline-six-builds.json' $results

        Copy-Bindings $hostHome 'retail'
        $sid = 'verify-rpipe-' + [guid]::NewGuid().ToString('N')
        Add-Content -LiteralPath $sessions -Value $sid
        $started = Invoke-Emu @('start','--session',$sid,'--addon',$lychee,'--channel','retail','--viewport','1600x900','--ui-scale','1.0') 'render-pipeline-start'
        try {
            Check ($started.status.boot_mode -eq 'full_game' -and !$started.status.lua_error_count) 'Render pipeline session failed full_game boot'
            $null = Invoke-CheckedApply $sid 'render-pipeline-open' @('--slash','/dev','--eval','LycheeToolkitWindow:IsShown() and A_Admin == nil')

            $basePng = Join-Path $proof 'render-pipeline-base.png'
            $null = Invoke-Emu @('screenshot','--session',$sid,'--adapter','warp','--out',$basePng) 'render-pipeline-base-capture'
            $baseM = Get-Content -LiteralPath "$basePng.manifest.json" -Raw | ConvertFrom-Json
            Check ($baseM.missing_assets -is [array] -and !$baseM.missing_assets.Count) 'Unresolved textures in render-pipeline-base.png'

            $null = Invoke-CheckedApply $sid 'render-pipeline-post-cvars' @('--eval','SetCVar("contrast","80"); SetCVar("brightness","65"); SetCVar("gamma","1.8"); SetCVar("colorblindSimulator","1"); SetCVar("colorblindWeaknessFactor","1.0"); return GetCVar("colorblindSimulator") == "1"')
            $postPng = Join-Path $proof 'render-pipeline-post.png'
            $null = Invoke-Emu @('screenshot','--session',$sid,'--adapter','warp','--out',$postPng) 'render-pipeline-post-capture'
            $postM = Get-Content -LiteralPath "$postPng.manifest.json" -Raw | ConvertFrom-Json
            Check ($postM.missing_assets -is [array] -and !$postM.missing_assets.Count) 'Unresolved textures in render-pipeline-post.png'
            Check ($baseM.pixel_sha256 -cne $postM.pixel_sha256) 'Post-processing CVars did not alter rendered GPU pixels'

            $postDiff = Invoke-Emu @('visual-diff','--reference',$basePng,'--candidate',$postPng,'--heatmap',(Join-Path $proof 'render-pipeline-post-heatmap.png')) 'render-pipeline-post-diff'
            Check ($postDiff.comparable -and !$postDiff.passed -and $postDiff.regions[0].different -gt 0) 'Post-process visual diff did not detect expected pixel shift'

            $null = Invoke-CheckedApply $sid 'render-pipeline-reset-cvars' @('--eval','SetCVar("contrast","50"); SetCVar("brightness","50"); SetCVar("gamma","1.0"); SetCVar("colorblindSimulator","0"); return true')

            $stepActions = @(1..10 | ForEach-Object { @{ op='step_clock'; delta_us=16667 } })
            $swStep = [Diagnostics.Stopwatch]::StartNew()
            $null = Invoke-CheckedApply $sid 'render-pipeline-perf-step' @('--actions-json',(ConvertTo-Json -InputObject $stepActions -Compress),'--eval','true')
            $swStep.Stop()

            $moveActions = @(1..10 | ForEach-Object { @{ op='dispatch_input'; input=@{ kind='mouse_move'; x=(400 + $_ * 20); y=300 } } })
            $swMove = [Diagnostics.Stopwatch]::StartNew()
            $null = Invoke-CheckedApply $sid 'render-pipeline-perf-move' @('--actions-json',(ConvertTo-Json -InputObject $moveActions -Compress),'--eval','true')
            $swMove.Stop()

            Save-Json 'render-pipeline-perf.json' ([ordered]@{
                viewport = '1600x900'
                step_clock_10_ms = $swStep.ElapsedMilliseconds
                mouse_move_10_ms = $swMove.ElapsedMilliseconds
                base_sha256 = $baseM.pixel_sha256
                post_sha256 = $postM.pixel_sha256
                post_diff_pixels = $postDiff.regions[0].different
            })
        } finally {
            $stopped = Invoke-Emu @('stop','--session',$sid) 'render-pipeline-stop'
            Check ($stopped.stopped -and $stopped.pid -eq $started.pid) "Host $sid did not acknowledge stop"
            $process = Get-Process -Id $started.pid -ErrorAction SilentlyContinue
            if ($process) { Check ($process.WaitForExit(10000)) "Host $sid remained alive after stop" }
        }
    }
    drive-wave4-ux {
        $actionsData = Invoke-Emu @('inspect','--kind','actions') 'wave4-actions-schema'
        $opCount = ($actionsData.payload.categories.PSObject.Properties | ForEach-Object { $_.Value.Count } | Measure-Object -Sum).Sum
        Check ($opCount -ge 50 -and $actionsData.payload.schema.oneOf.Count -ge 50) "Expected >= 50 documented AdminAction operations, got $opCount"

        $wtfRoot = Join-Path $work 'WTF'
        $acctSv = Join-Path $wtfRoot 'Account\TestAcct\SavedVariables'
        $charSv = Join-Path $wtfRoot 'Account\TestAcct\TestRealm\TestChar\SavedVariables'
        [IO.Directory]::CreateDirectory($acctSv) | Out-Null
        [IO.Directory]::CreateDirectory($charSv) | Out-Null
        Set-Content -LiteralPath (Join-Path $acctSv 'Lychee Dev.lua') -Value 'LycheeToolkitDB = { wtfProbe = "from-account" }'
        Set-Content -LiteralPath (Join-Path $charSv 'Lychee Dev.lua') -Value 'LycheeToolkitCharDB = { charProbe = 77 }'
        $wtfBefore = Get-Inventory $wtfRoot

        $actions = @(
            @{ op='set_money'; copper=123456 },
            @{ op='set_group'; is_raid=$true; members=@(@{ unit='raid1'; name='Lead'; class_file='PALADIN'; role='TANK' }, @{ unit='raid6'; name='Heal'; class_file='PRIEST'; role='HEALER' }) },
            @{ op='spawn_nameplate'; unit='nameplate1'; name='Dummy'; health=500; max_health=1000 },
            @{ op='set_secrecy'; auras=$true }
        )
        $eval = @'
local b = CreateFrame("Button", "VerifyBindBtn", UIParent)
b:RegisterForClicks("AnyDown", "AnyUp")
local clicked = 0
b:SetScript("OnClick", function(_, btn) if btn == "RightButton" then clicked = clicked + 1 end end)
SetBindingClick("SHIFT-F", "VerifyBindBtn", "RightButton")
return (LycheeToolkitDB and LycheeToolkitDB.wtfProbe == "from-account")
    and GetMoney() == 123456
    and IsInRaid()
    and C_NamePlate.GetNamePlateForUnit("nameplate1") ~= nil
    and C_Secrets.ShouldAurasBeSecret()
    and A_Admin == nil
'@
        $instance = Join-Path $work 'wave4-run'
        $r = Invoke-ReadOnlyRun $instance 'wave4-wtf-admin-run' @(
            '--addon',$lychee,'--blizzard-ui','minimal',
            '--import-wtf',$wtfRoot,
            '--actions-json',(ConvertTo-Json -InputObject $actions -Depth 8 -Compress),
            '--eval',$eval
        )
        Check ($r.data.eval_result -eq 'true' -and !$r.data.lua_errors.Count) "wave4-ux eval failed: $($r.data.eval_result) errs=$($r.data.lua_errors -join '; ')"
        Check ((Get-Inventory $wtfRoot) -eq $wtfBefore) 'Read-only --import-wtf mutated the source WTF directory!'

        $bindActions = @(
            @{ op='eval_addon_lua'; code='VerifyBindHits = 0; local b = CreateFrame("Button", "VerifyKeyBtn", UIParent); b:RegisterForClicks("AnyDown"); b:SetScript("OnClick", function(_, btn) if btn == "RightButton" then VerifyBindHits = VerifyBindHits + 1 end end); SetBindingClick("SHIFT-F", "VerifyKeyBtn", "RightButton")' },
            @{ op='dispatch_input'; input=@{ kind='key_down'; key='F'; shift=$true; ctrl=$false; alt=$false } }
        )
        $rBind = Invoke-ReadOnlyRun (Join-Path $work 'wave4-bind') 'wave4-keybind-run' @(
            '--addon',$lychee,'--blizzard-ui','minimal',
            '--actions-json',(ConvertTo-Json -InputObject $bindActions -Depth 8 -Compress),
            '--slash','/fstack',
            '--eval','return VerifyBindHits == 1 and A_Admin == nil'
        )
        Check ($rBind.data.eval_result -eq 'true' -and !$rBind.data.lua_errors.Count) "wave4 keybind/fstack failed: $($rBind.data.eval_result)"

        Save-Json 'wave4-ux.json' ([ordered]@{
            documented_actions = $opCount
            wtf_immutable = ((Get-Inventory $wtfRoot) -eq $wtfBefore)
            admin_readback = $r.data.eval_result
            keybind_fstack = $rBind.data.eval_result
        })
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
