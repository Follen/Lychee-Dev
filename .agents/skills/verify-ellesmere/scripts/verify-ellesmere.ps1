[CmdletBinding()]
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateSet(
        'doctor',
        'drive-dropdowns-and-ellipsis',
        'drive-combat-text-and-scroll',
        'drive-slider-drag-and-search',
        'drive-wtf-and-reload',
        'drive-pages-and-tooltips',
        'cleanup'
    )]
    [string]$Action,

    [string]$Binary = '',
    [string]$WorkDir = (Join-Path $env:TEMP 'lychee-verify-ellesmere-work'),
    [string]$ProofDir = (Join-Path $env:TEMP 'lychee-verify-ellesmere-proof'),
    [string]$WowRoot = 'D:\Game\World of Warcraft'
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Resolve-BinaryPath {
    if ($Binary -and (Test-Path $Binary)) {
        return (Resolve-Path $Binary).Path
    }
    $rel = Join-Path (Get-Location) 'target\release\lycheedev.exe'
    if (Test-Path $rel) { return (Resolve-Path $rel).Path }
    $dbg = Join-Path (Get-Location) 'target\debug\lycheedev.exe'
    if (Test-Path $dbg) { return (Resolve-Path $dbg).Path }
    throw "lycheedev.exe not found; build with 'cargo build --release -p lychee-cli' or pass -Binary."
}

function Invoke-CliJson {
    param(
        [string]$Exe,
        [string[]]$CliArgs
    )
    $raw = & $Exe @CliArgs 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) {
        throw "CLI failed (exit $LASTEXITCODE): $Exe $($CliArgs -join ' ')`n$raw"
    }
    $parsed = $raw | ConvertFrom-Json
    if (-not $parsed.ok) {
        throw "CLI returned ok=false: $($parsed.error.message)`n$raw"
    }
    return $parsed
}

function Get-EllesmereAddonDirs {
    $addonsRoot = Join-Path $WowRoot '_retail_\Interface\AddOns'
    if (-not (Test-Path $addonsRoot)) {
        throw "Retail AddOns directory not found: $addonsRoot"
    }
    $dirs = @(Get-ChildItem $addonsRoot -Directory | Where-Object { $_.Name -like 'EllesmereUI*' } | Sort-Object Name | Select-Object -ExpandProperty FullName)
    if ($dirs.Count -lt 20) {
        throw "Expected >= 20 EllesmereUI* addons under $addonsRoot, found $($dirs.Count)"
    }
    return $dirs
}

function Get-SessionLedgerPath {
    return (Join-Path $WorkDir 'sessions.json')
}

function Register-SessionId {
    param([string]$SessionId)
    New-Item -ItemType Directory -Force -Path $WorkDir | Out-Null
    $ledger = Get-SessionLedgerPath
    $ids = @()
    if (Test-Path $ledger) {
        $existing = Get-Content $ledger -Raw | ConvertFrom-Json
        if ($existing) { $ids = @($existing) }
    }
    if ($ids -notcontains $SessionId) {
        $ids += $SessionId
    }
    $ids | ConvertTo-Json | Set-Content -Encoding utf8 $ledger
}

function Start-EllesmereSession {
    param(
        [string]$Exe,
        [string]$Suffix,
        [switch]$ImportWtf
    )
    New-Item -ItemType Directory -Force -Path $WorkDir | Out-Null
    New-Item -ItemType Directory -Force -Path $ProofDir | Out-Null
    $svDir = Join-Path $WorkDir "sv-$Suffix"
    if (Test-Path $svDir) { Remove-Item -Recurse -Force $svDir }
    New-Item -ItemType Directory -Force -Path $svDir | Out-Null

    $sessionId = "verify-eui-$Suffix-$([guid]::NewGuid().ToString('N').Substring(0,8))"
    Register-SessionId -SessionId $sessionId

    $cliArgs = @(
        'emulate', 'start',
        '--channel', 'retail',
        '--locale', 'zhCN',
        '--viewport', '1920x1080',
        '--scenario', 'none',
        '--saved-vars', $svDir,
        '--session', $sessionId
    )
    if ($ImportWtf) {
        $wtfDir = Join-Path $WowRoot '_retail_\WTF'
        $cliArgs += @('--import-wtf', $wtfDir)
    }
    foreach ($dir in (Get-EllesmereAddonDirs)) {
        $cliArgs += @('--addon', $dir)
    }
    $res = Invoke-CliJson -Exe $Exe -CliArgs $cliArgs
    $loaded = @($res.data.status.loaded_addons)
    if ($loaded -notcontains 'EllesmereUI') {
        throw "EllesmereUI failed to load in session $sessionId"
    }
    return $sessionId
}

function Stop-EllesmereSession {
    param(
        [string]$Exe,
        [string]$SessionId
    )
    try {
        & $Exe emulate stop --session $SessionId 2>&1 | Out-Null
    } catch {
        # Ignore already stopped sessions during teardown
    }
}

function Invoke-Apply {
    param(
        [string]$Exe,
        [string]$SessionId,
        [string]$RequestId,
        [string]$Slash = '',
        [string]$Eval = '',
        [object[]]$Actions = @()
    )
    $cliArgs = @('emulate', 'apply', '--session', $SessionId, '--request-id', $RequestId)
    if ($Slash) { $cliArgs += @('--slash', $Slash) }
    if ($Eval) { $cliArgs += @('--eval', $Eval) }
    if ($Actions.Count -gt 0) {
        $actionsFile = Join-Path $WorkDir "actions-$RequestId.json"
        $json = ConvertTo-Json -InputObject @($Actions) -Depth 10 -Compress
        [System.IO.File]::WriteAllText($actionsFile, $json, [System.Text.UTF8Encoding]::new($false))
        $cliArgs += @('--actions-file', $actionsFile)
    }
    return Invoke-CliJson -Exe $Exe -CliArgs $cliArgs
}

function Save-ProofJson {
    param([string]$Name, [object]$Data)
    New-Item -ItemType Directory -Force -Path $ProofDir | Out-Null
    $path = Join-Path $ProofDir $Name
    $Data | ConvertTo-Json -Depth 10 | Set-Content -Encoding utf8 $path
    return $path
}

function Capture-ProofScreenshot {
    param([string]$Exe, [string]$SessionId, [string]$FileName)
    New-Item -ItemType Directory -Force -Path $ProofDir | Out-Null
    $out = Join-Path $ProofDir $FileName
    return Invoke-CliJson -Exe $Exe -CliArgs @('emulate', 'screenshot', '--session', $SessionId, '--out', $out)
}

function Get-RowControlGeometry {
    param(
        [string]$Exe,
        [string]$SessionId,
        [string]$RequestId,
        [string]$RowLabel
    )
    $lua = @"
local target = "$RowLabel"
local function screenXY(f)
    local l, b, w, h = f:GetRect()
    if not l or not w or w <= 0 or h <= 0 then return nil end
    local s = f:GetEffectiveScale() or 1
    local sh = GetScreenHeight()
    local x = l * s
    local y = sh - (b + h) * s
    return x, y, w * s, h * s
end
local function walk(f)
    if not f or (f.IsForbidden and f:IsForbidden()) or not f:IsVisible() then return nil end
    if f._leftRegion and f._leftRegion._control then
        for _, r in ipairs({ f._leftRegion:GetRegions() }) do
            if r.GetText and r:GetText() == target then
                local c = f._leftRegion._control
                local x, y, w, h = screenXY(c)
                if x then return string.format("%.2f,%.2f,%.2f,%.2f", x, y, w, h) end
            end
        end
    end
    if f._rightRegion and f._rightRegion._control then
        for _, r in ipairs({ f._rightRegion:GetRegions() }) do
            if r.GetText and r:GetText() == target then
                local c = f._rightRegion._control
                local x, y, w, h = screenXY(c)
                if x then return string.format("%.2f,%.2f,%.2f,%.2f", x, y, w, h) end
            end
        end
    end
    for _, child in ipairs({ f:GetChildren() }) do
        local hit = walk(child)
        if hit then return hit end
    end
    return nil
end
local root = _G.EllesmereUIOptionsFrame or UIParent
return walk(root) or ""
"@
    $res = Invoke-Apply -Exe $Exe -SessionId $SessionId -RequestId $RequestId -Eval $lua
    $raw = [string]$res.data.eval_result
    if (-not $raw) { throw "Could not find visible control for row label '$RowLabel'" }
    $parts = $raw.Split(',') | ForEach-Object { [double]$_ }
    return [pscustomobject]@{
        x  = $parts[0]
        y  = $parts[1]
        w  = $parts[2]
        h  = $parts[3]
        cx = [math]::Round($parts[0] + $parts[2] / 2.0, 1)
        cy = [math]::Round($parts[1] + $parts[3] / 2.0, 1)
    }
}

$exe = Resolve-BinaryPath

switch ($Action) {
    'doctor' {
        $doc = Invoke-CliJson -Exe $exe -CliArgs @('emulate', 'inspect', '--kind', 'doctor')
        $addons = Get-EllesmereAddonDirs
        $wtfDir = Join-Path $WowRoot '_retail_\WTF'
        if (-not (Test-Path $wtfDir)) { throw "WTF directory missing: $wtfDir" }
        $payload = [pscustomobject]@{
            ok          = $true
            binary      = $exe
            addon_count = $addons.Count
            wtf_dir     = $wtfDir
            doctor      = $doc.data.payload
        }
        $path = Save-ProofJson -Name 'doctor.json' -Data $payload
        Write-Output "DOCTOR PASS -> $path (addons=$($addons.Count))"
    }

    'drive-dropdowns-and-ellipsis' {
        $sid = Start-EllesmereSession -Exe $exe -Suffix 'dropdowns' -ImportWtf
        try {
            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'dd-open-eui' -Slash '/eui' | Out-Null
            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'dd-settle' -Actions @(@{ op = 'step_frames'; frames = 5 }) | Out-Null
            $shot1 = Capture-ProofScreenshot -Exe $exe -SessionId $sid -FileName 'eui-buttons-ellipsis.png'

            # Verify bounded single-line truncation attributes on a long dropdown label (战斗文本 has 6 default FCT items)
            $checkEllipsis = Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'dd-check-ellipsis' -Eval @'
local function findBtn(f, target)
    if not f or (f.IsForbidden and f:IsForbidden()) or not f:IsVisible() then return nil end
    if f._leftRegion and f._leftRegion._control then
        for _, r in ipairs({ f._leftRegion:GetRegions() }) do
            if r.GetText and r:GetText() == target then
                local btn = f._leftRegion._control
                for _, reg in ipairs({ btn:GetRegions() }) do
                    if reg.GetObjectType and reg:GetObjectType() == "FontString" then
                        return string.format("wrap=%s;max=%d;trunc=%s;w=%.1f;btnW=%.1f;text=%s",
                            tostring(reg:CanWordWrap()), reg:GetMaxLines(), tostring(reg:IsTruncated()),
                            reg:GetWidth(), btn:GetWidth(), tostring(reg:GetText()))
                    end
                end
            end
        end
    end
    for _, ch in ipairs({ f:GetChildren() }) do
        local hit = findBtn(ch, target)
        if hit then return hit end
    end
end
return findBtn(UIParent, "战斗文本") or findBtn(UIParent, "EUI 按钮") or "MISSING"
'@
            if ($checkEllipsis.data.eval_result -notmatch 'wrap=false;max=1;trunc=true;') {
                throw "Expected long dropdown label to be single-line truncated, got: $($checkEllipsis.data.eval_result)"
            }

            # Click dropdown A (EUI 选项主题, right column), then click dropdown B (EUI 按钮, left column) and verify mutual exclusion
            $ddA = Get-RowControlGeometry -Exe $exe -SessionId $sid -RequestId 'dd-geo-a' -RowLabel 'EUI 选项主题'
            $ddB = Get-RowControlGeometry -Exe $exe -SessionId $sid -RequestId 'dd-geo-b' -RowLabel 'EUI 按钮'

            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'dd-click-a' -Actions @(
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_move'; x = $ddA.cx; y = $ddA.cy } },
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_down'; button = 'left'; x = $ddA.cx; y = $ddA.cy } },
                @{ op = 'step_frames'; frames = 2 },
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_up'; button = 'left'; x = $ddA.cx; y = $ddA.cy } },
                @{ op = 'step_frames'; frames = 3 }
            ) | Out-Null

            $countAfterA = Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'dd-count-a' -Eval @'
local n = 0
local ov = EllesmereUI.OverlayParent and EllesmereUI.OverlayParent() or UIParent
for _, ch in ipairs({ ov:GetChildren() }) do
    if (not ch.IsForbidden or not ch:IsForbidden()) and ch:IsVisible() and ch:GetFrameStrata() == "FULLSCREEN_DIALOG" and ch:GetFrameLevel() >= 190 then n = n + 1 end
end
return tostring(n)
'@

            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'dd-click-b' -Actions @(
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_move'; x = $ddB.cx; y = $ddB.cy } },
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_down'; button = 'left'; x = $ddB.cx; y = $ddB.cy } },
                @{ op = 'step_frames'; frames = 2 },
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_up'; button = 'left'; x = $ddB.cx; y = $ddB.cy } },
                @{ op = 'step_frames'; frames = 3 }
            ) | Out-Null

            $countAfterB = Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'dd-count-b' -Eval @'
local n = 0
local ov = EllesmereUI.OverlayParent and EllesmereUI.OverlayParent() or UIParent
for _, ch in ipairs({ ov:GetChildren() }) do
    if (not ch.IsForbidden or not ch:IsForbidden()) and ch:IsVisible() and ch:GetFrameStrata() == "FULLSCREEN_DIALOG" and ch:GetFrameLevel() >= 190 then n = n + 1 end
end
return tostring(n)
'@
            $shot2 = Capture-ProofScreenshot -Exe $exe -SessionId $sid -FileName 'dropdown-switch.png'

            if ([int]$countAfterA.data.eval_result -ne 1 -or [int]$countAfterB.data.eval_result -ne 1) {
                throw "Dropdown mutual exclusion failed: afterA=$($countAfterA.data.eval_result), afterB=$($countAfterB.data.eval_result)"
            }

            $proof = [pscustomobject]@{
                ok             = $true
                ellipsis_probe = $checkEllipsis.data.eval_result
                open_after_a   = [int]$countAfterA.data.eval_result
                open_after_b   = [int]$countAfterB.data.eval_result
                screenshots    = @($shot1.data.png_path, $shot2.data.png_path)
            }
            $path = Save-ProofJson -Name 'dropdowns-ellipsis.json' -Data $proof
            Write-Output "DRIVE DROPDOWNS & ELLIPSIS PASS -> $path"
        } finally {
            Stop-EllesmereSession -Exe $exe -SessionId $sid
        }
    }

    'drive-combat-text-and-scroll' {
        $sid = Start-EllesmereSession -Exe $exe -Suffix 'combat-scroll' -ImportWtf
        try {
            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ct-open-eui' -Slash '/eui' | Out-Null
            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ct-settle' -Actions @(@{ op = 'step_frames'; frames = 5 }) | Out-Null

            # Verify all 8 Retail floatingCombatText*_v2 CVars are exposed via C_CVar.GetCVarInfo
            $cvarCheck = Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ct-cvars' -Eval @'
local keys = {
    "floatingCombatTextCombatDamage_v2",
    "floatingCombatTextCombatLogPeriodicSpells_v2",
    "floatingCombatTextPetMeleeDamage_v2",
    "floatingCombatTextPetSpellDamage_v2",
    "floatingCombatTextCombatHealing_v2",
    "floatingCombatTextCombatHealingAbsorbTarget_v2",
    "floatingCombatTextSpellMechanics_v2",
    "floatingCombatTextSpellMechanicsOther_v2",
}
local found = 0
for _, k in ipairs(keys) do
    if C_CVar.GetCVarInfo(k) then found = found + 1 end
end
return tostring(found)
'@
            if ([int]$cvarCheck.data.eval_result -ne 8) {
                throw "Expected 8 Retail FCT CVars via C_CVar.GetCVarInfo, got $($cvarCheck.data.eval_result)"
            }

            # Scroll the General page via real MouseWheel events, then locate & click 战斗文本
            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ct-scroll' -Actions @(
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_move'; x = 960; y = 540 } },
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_wheel'; x = 960; y = 540; delta = -3 } },
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_wheel'; x = 960; y = 540; delta = -3 } },
                @{ op = 'step_frames'; frames = 10 }
            ) | Out-Null

            $ctBtn = Get-RowControlGeometry -Exe $exe -SessionId $sid -RequestId 'ct-geo' -RowLabel '战斗文本'
            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ct-click' -Actions @(
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_move'; x = $ctBtn.cx; y = $ctBtn.cy } },
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_click'; button = 'left'; x = $ctBtn.cx; y = $ctBtn.cy } },
                @{ op = 'step_frames'; frames = 5 }
            ) | Out-Null

            $menuProbe = Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ct-menu-probe' -Eval @'
local ov = EllesmereUI.OverlayParent and EllesmereUI.OverlayParent() or UIParent
local sh = GetScreenHeight()
for _, ch in ipairs({ ov:GetChildren() }) do
    if (not ch.IsForbidden or not ch:IsForbidden()) and ch:IsVisible() and ch:GetFrameStrata() == "FULLSCREEN_DIALOG" and ch:GetFrameLevel() >= 190 then
        local l, b, w, h = ch:GetRect()
        local s = ch:GetEffectiveScale() or 1
        local y = sh - (b + h) * s
        return string.format("x=%.1f;y=%.1f;w=%.1f;h=%.1f;bottom=%.1f", l * s, y, w * s, h * s, y + h * s)
    end
end
return "NO_MENU"
'@
            $shot = Capture-ProofScreenshot -Exe $exe -SessionId $sid -FileName 'combat-text-open.png'

            if ($menuProbe.data.eval_result -eq 'NO_MENU') {
                throw "Combat Text dropdown menu did not open"
            }
            if ($menuProbe.data.eval_result -match 'h=([0-9.]+);bottom=([0-9.]+)') {
                $menuH = [double]$Matches[1]
                $menuBot = [double]$Matches[2]
                if ($menuH -lt 200) {
                    throw "Combat Text dropdown menu too short ($menuH px) — FCT items missing!"
                }
                if ($menuBot -gt 1082) {
                    throw "Combat Text dropdown menu overflowed viewport bottom ($menuBot > 1080)!"
                }
            } else {
                throw "Unexpected menu probe format: $($menuProbe.data.eval_result)"
            }

            $proof = [pscustomobject]@{
                ok         = $true
                fct_cvars  = [int]$cvarCheck.data.eval_result
                button     = $ctBtn
                menu_probe = $menuProbe.data.eval_result
                screenshot = $shot.data.png_path
            }
            $path = Save-ProofJson -Name 'combat-text-scroll.json' -Data $proof
            Write-Output "DRIVE COMBAT TEXT & SCROLL PASS -> $path ($($menuProbe.data.eval_result))"
        } finally {
            Stop-EllesmereSession -Exe $exe -SessionId $sid
        }
    }

    'drive-slider-drag-and-search' {
        $sid = Start-EllesmereSession -Exe $exe -Suffix 'slider-search' -ImportWtf
        try {
            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ss-open-eui' -Slash '/eui' | Out-Null
            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ss-settle' -Actions @(@{ op = 'step_frames'; frames = 5 }) | Out-Null

            # 1. Drag 最大镜头距离 slider left and confirm CVar changes live
            $sliderBefore = (Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ss-cam-before' -Eval 'return tostring(GetCVar("cameraDistanceMaxZoomFactor"))').data.eval_result
            $sliderGeo = Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ss-slider-geo' -Eval @'
local sh = GetScreenHeight()
local function walk(f)
    if not f or (f.IsForbidden and f:IsForbidden()) or not f:IsVisible() then return nil end
    if f._leftRegion then
        for _, r in ipairs({ f._leftRegion:GetRegions() }) do
            if r.GetText and r:GetText() == "最大镜头距离" then
                for _, ch in ipairs({ f._leftRegion:GetChildren() }) do
                    if (not ch.IsForbidden or not ch:IsForbidden()) and ch:IsVisible() and ch:GetObjectType() == "Frame" then
                        local l, b, w, h = ch:GetRect()
                        local s = ch:GetEffectiveScale() or 1
                        if l and w * s > 80 and h * s >= 14 and h * s <= 30 then
                            return string.format("%.1f,%.1f,%.1f,%.1f", l * s, sh - (b + h) * s, w * s, h * s)
                        end
                    end
                end
            end
        end
    end
    for _, ch in ipairs({ f:GetChildren() }) do
        local hit = walk(ch)
        if hit then return hit end
    end
end
return walk(UIParent) or ""
'@
            if (-not $sliderGeo.data.eval_result) { throw "Could not find 最大镜头距离 slider" }
            $sp = $sliderGeo.data.eval_result.Split(',') | ForEach-Object { [double]$_ }
            $sx0 = [math]::Round($sp[0] + $sp[2] * 0.85, 1)
            $sx1 = [math]::Round($sp[0] + $sp[2] * 0.15, 1)
            $sy  = [math]::Round($sp[1] + $sp[3] * 0.5, 1)

            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ss-drag-slider' -Actions @(
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_move'; x = $sx0; y = $sy } },
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_down'; button = 'left'; x = $sx0; y = $sy } },
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_move'; x = $sx1; y = $sy } },
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_up'; button = 'left'; x = $sx1; y = $sy } },
                @{ op = 'step_frames'; frames = 3 }
            ) | Out-Null
            $sliderAfter = (Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ss-cam-after' -Eval 'return tostring(GetCVar("cameraDistanceMaxZoomFactor"))').data.eval_result
            if ([double]$sliderAfter -ge [double]$sliderBefore) {
                throw "Dragging slider left did not reduce cameraDistanceMaxZoomFactor: before=$sliderBefore after=$sliderAfter"
            }

            # 2. Click search EditBox, type character, assert GetCurrentKeyBoardFocus(), click outside, assert blur
            $editGeo = Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ss-edit-geo' -Eval @'
local sh = GetScreenHeight()
local function walk(f)
    if not f or (f.IsForbidden and f:IsForbidden()) or not f:IsVisible() then return nil end
    if f:GetObjectType() == "EditBox" then
        local l, b, w, h = f:GetRect()
        local s = f:GetEffectiveScale() or 1
        if l and w * s > 150 and h * s >= 20 and h * s <= 40 then
            return string.format("%.1f,%.1f,%.1f,%.1f", l * s, sh - (b + h) * s, w * s, h * s)
        end
    end
    for _, ch in ipairs({ f:GetChildren() }) do
        local hit = walk(ch)
        if hit then return hit end
    end
end
return walk(UIParent) or ""
'@
            if (-not $editGeo.data.eval_result) { throw "Could not find visible search EditBox" }
            $ep = $editGeo.data.eval_result.Split(',') | ForEach-Object { [double]$_ }
            $ecx = [math]::Round($ep[0] + $ep[2] * 0.5, 1)
            $ecy = [math]::Round($ep[1] + $ep[3] * 0.5, 1)

            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ss-focus-type' -Actions @(
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_click'; button = 'left'; x = $ecx; y = $ecy } },
                @{ op = 'dispatch_input'; input = @{ kind = 'char_input'; text = 'E' } },
                @{ op = 'step_frames'; frames = 2 }
            ) | Out-Null
            $focusedWhileTyping = (Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ss-focused' -Eval 'local f = GetCurrentKeyBoardFocus(); return f and f:GetObjectType() or "NIL"').data.eval_result

            # Click empty header area outside EditBox to verify blur
            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ss-blur-click' -Actions @(
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_click'; button = 'left'; x = 680; y = 130 } },
                @{ op = 'step_frames'; frames = 2 }
            ) | Out-Null
            $focusedAfterBlur = (Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'ss-blurred' -Eval 'local f = GetCurrentKeyBoardFocus(); return f and f:GetObjectType() or "NIL"').data.eval_result

            if ($focusedWhileTyping -ne 'EditBox' -or $focusedAfterBlur -ne 'NIL') {
                throw "EditBox focus/blur failed: whileTyping=$focusedWhileTyping afterBlur=$focusedAfterBlur"
            }

            $shot = Capture-ProofScreenshot -Exe $exe -SessionId $sid -FileName 'slider-search-after.png'
            $proof = [pscustomobject]@{
                ok                    = $true
                camera_before         = $sliderBefore
                camera_after          = $sliderAfter
                focused_while_typing  = $focusedWhileTyping
                focused_after_outside = $focusedAfterBlur
                screenshot            = $shot.data.png_path
            }
            $path = Save-ProofJson -Name 'slider-search-drag.json' -Data $proof
            Write-Output "DRIVE SLIDER & SEARCH FOCUS PASS -> $path (cam: $sliderBefore -> $sliderAfter)"
        } finally {
            Stop-EllesmereSession -Exe $exe -SessionId $sid
        }
    }

    'drive-wtf-and-reload' {
        $wtfDir = Join-Path $WowRoot '_retail_\WTF'
        $beforeFiles = @(Get-ChildItem $wtfDir -Recurse -File -ErrorAction SilentlyContinue)
        $beforeCount = $beforeFiles.Count
        $beforeMaxWrite = ($beforeFiles | Measure-Object LastWriteTimeUtc -Maximum).Maximum

        $sid = Start-EllesmereSession -Exe $exe -Suffix 'wtf-reload' -ImportWtf
        try {
            $dbLoaded = (Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'wr-db' -Eval 'return type(EllesmereUIDB) .. ":" .. tostring(GetFramerate())').data.eval_result
            if ($dbLoaded -ne 'table:60') {
                throw "Expected EllesmereUIDB table and GetFramerate()==60, got $dbLoaded"
            }

            # Trigger real in-game ReloadUI() via /reload
            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'wr-reload' -Slash '/reload' | Out-Null
            $reloaded = Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'wr-reload-settle' -Actions @(@{ op = 'step_frames'; frames = 5 })
            $gen = [int]$reloaded.data.receipt.generation
            if ($gen -lt 2) {
                throw "Expected ReloadUI() to advance generation to >= 2, got $gen"
            }

            $openAfter = Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'wr-open-eui' -Slash '/eui'
            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'wr-open-settle' -Actions @(@{ op = 'step_frames'; frames = 5 }) | Out-Null
            $shot = Capture-ProofScreenshot -Exe $exe -SessionId $sid -FileName 'after-reload.png'

            # Verify zero regressions for fixed error signatures across all session Lua errors
            $status = Invoke-CliJson -Exe $exe -CliArgs @('emulate', 'inspect', '--kind', 'status', '--session', $sid)
            $stateDump = Invoke-CliJson -Exe $exe -CliArgs @('emulate', 'inspect', '--kind', 'state', '--session', $sid)
            $allErrors = @()
            if ($stateDump.data.payload.PSObject.Properties.Name -contains 'lua_errors') {
                $allErrors = @($stateDump.data.payload.lua_errors)
            }
            $forbidden = @(
                'hook target must be a function',
                'EllesmereUIDataBars/Blocks/Stats.lua:352',
                'EllesmereUIDataBars/Blocks/Clock.lua:133',
                'Blizzard_CustomAuraContainer.lua:800',
                'EventImplementation.lua:90',
                'attempt to compare local ''show'''
            )
            foreach ($err in $allErrors) {
                foreach ($pat in $forbidden) {
                    if ($err -like "*$pat*") {
                        throw "Regression error matched '$pat': $err"
                    }
                }
            }

            # Verify real WTF directory was not mutated
            $afterFiles = @(Get-ChildItem $wtfDir -Recurse -File -ErrorAction SilentlyContinue)
            $afterMaxWrite = ($afterFiles | Measure-Object LastWriteTimeUtc -Maximum).Maximum
            if ($afterFiles.Count -ne $beforeCount -or $afterMaxWrite -ne $beforeMaxWrite) {
                throw "Read-only --import-wtf mutated WTF directory! before=($beforeCount,$beforeMaxWrite) after=($($afterFiles.Count),$afterMaxWrite)"
            }

            $proof = [pscustomobject]@{
                ok                   = $true
                db_and_fps           = $dbLoaded
                reload_generation    = $gen
                open_eui_lua_errors  = @($openAfter.data.receipt.lua_errors).Count
                wtf_file_count       = $beforeCount
                wtf_unchanged        = $true
                screenshot           = $shot.data.png_path
            }
            $path = Save-ProofJson -Name 'wtf-reload.json' -Data $proof
            Write-Output "DRIVE WTF & RELOAD PASS -> $path (generation=$gen, wtf_unchanged=True)"
        } finally {
            Stop-EllesmereSession -Exe $exe -SessionId $sid
        }
    }

    'drive-pages-and-tooltips' {
        $sid = Start-EllesmereSession -Exe $exe -Suffix 'pages-tooltips' -ImportWtf
        try {
            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'pt-open-eui' -Slash '/eui' | Out-Null
            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'pt-settle' -Actions @(@{ op = 'step_frames'; frames = 5 }) | Out-Null

            # 1. Hover 重叠循环 dropdown to trigger widget tooltip and verify text rect sits strictly inside tooltip frame
            $cycleCtrl = Get-RowControlGeometry -Exe $exe -SessionId $sid -RequestId 'pt-geo-cycle' -RowLabel '重叠循环'
            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'pt-hover-cycle' -Actions @(
                @{ op = 'dispatch_input'; input = @{ kind = 'mouse_move'; x = $cycleCtrl.cx; y = $cycleCtrl.cy } },
                @{ op = 'step_frames'; frames = 6 }
            ) | Out-Null
            $ttProbe = Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'pt-tt-probe' -Eval @'
local best
for _, ch in ipairs({ UIParent:GetChildren() }) do
    if not ch:IsForbidden() and ch:IsVisible() and ch:GetFrameStrata() == "TOOLTIP" then
        for _, r in ipairs({ ch:GetRegions() }) do
            if r:IsObjectType("FontString") and r:IsVisible() and r:GetText() and r:GetText():find("解锁模式") then
                local tl, tb, tw, th = ch:GetRect()
                local xl, xb, xw, xh = r:GetRect()
                best = string.format("tt=%.1f,%.1f,%.1f,%.1f;tx=%.1f,%.1f,%.1f,%.1f;inside=%s",
                    tl or 0, tb or 0, tw or 0, th or 0,
                    xl or 0, xb or 0, xw or 0, xh or 0,
                    tostring(tb and xb and th and xh and (xb >= tb - 2) and (xb + xh <= tb + th + 2)))
            end
        end
    end
end
return best or "NO_TOOLTIP"
'@
            $shotTT = Capture-ProofScreenshot -Exe $exe -SessionId $sid -FileName 'tooltip-aligned.png'
            if ($ttProbe.data.eval_result -notmatch 'inside=true') {
                throw "Widget tooltip text not inside tooltip box: $($ttProbe.data.eval_result)"
            }

            # 2. Switch to 动作条 -> 条显示 and verify contentHeaderFrame has effective_alpha > 0.9 and visible controls
            $abProbe = Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'pt-actionbars' -Eval @'
local sidebar = ({ EllesmereUIClickArea:GetChildren() })[3]
local function findBtn(f, want)
    for _, c in ipairs({ f:GetChildren() }) do
        if c:IsObjectType("Button") and c:GetScript("OnClick") and c:IsShown() then
            for _, r in ipairs({ c:GetRegions() }) do
                if r:IsObjectType("FontString") and r:GetText() == want then return c end
            end
        end
        local sub = findBtn(c, want)
        if sub then return sub end
    end
end
local btn = findBtn(sidebar, "动作条")
if not btn then return "NO_AB_BTN" end
btn:Click()
local ca6 = ({ EllesmereUIClickArea:GetChildren() })[6]
local l, b, w, h = ca6:GetRect()
return string.format("shown=%s;effA=%.2f;kids=%d;w=%.0f;h=%.0f",
    tostring(ca6:IsShown()), ca6:GetEffectiveAlpha(), #{ ca6:GetChildren() }, w or 0, h or 0)
'@
            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'pt-ab-settle' -Actions @(@{ op = 'step_frames'; frames = 5 }) | Out-Null
            $shotAB = Capture-ProofScreenshot -Exe $exe -SessionId $sid -FileName 'actionbars-header.png'
            if ($abProbe.data.eval_result -notmatch 'shown=true;effA=0\.9[0-9]|shown=true;effA=1\.00') {
                throw "ActionBars contentHeaderFrame missing or transparent: $($abProbe.data.eval_result)"
            }

            # 3. Switch to 单位框体 -> 主框体 and verify non-blank content + effective_alpha > 0.9
            $ufProbe = Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'pt-unitframes' -Eval @'
local sidebar = ({ EllesmereUIClickArea:GetChildren() })[3]
local function findBtn(f, want)
    for _, c in ipairs({ f:GetChildren() }) do
        if c:IsObjectType("Button") and c:GetScript("OnClick") and c:IsShown() then
            for _, r in ipairs({ c:GetRegions() }) do
                if r:IsObjectType("FontString") and r:GetText() == want then return c end
            end
        end
        local sub = findBtn(c, want)
        if sub then return sub end
    end
end
local btn = findBtn(sidebar, "单位框体")
if not btn then return "NO_UF_BTN" end
btn:Click()
local sc = EllesmereUIScrollFrame:GetScrollChild()
for _, c in ipairs({ sc:GetChildren() }) do
    if c:IsShown() then
        return string.format("kids=%d;effA=%.2f", #{ c:GetChildren() }, c:GetEffectiveAlpha())
    end
end
return "NO_SHOWN_PAGE"
'@
            Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'pt-uf-settle' -Actions @(@{ op = 'step_frames'; frames = 5 }) | Out-Null
            $shotUF = Capture-ProofScreenshot -Exe $exe -SessionId $sid -FileName 'unitframes-main.png'
            if ($ufProbe.data.eval_result -notmatch '^kids=([1-9][0-9]+);effA=(0\.9[0-9]|1\.00)$') {
                throw "UnitFrames Main Frames page blank or transparent: $($ufProbe.data.eval_result)"
            }

            # 4. Sweep 姓名板/常规, 大秘境工具/打断追踪器, 体验优化/位移警报 and check zero GetSpellInfo / interval curve errors
            $sweepProbe = Invoke-Apply -Exe $exe -SessionId $sid -RequestId 'pt-sweep' -Eval @'
local sidebar = ({ EllesmereUIClickArea:GetChildren() })[3]
local tabBar = ({ EllesmereUIClickArea:GetChildren() })[5]
local function findBtn(f, want)
    for _, c in ipairs({ f:GetChildren() }) do
        if c:IsObjectType("Button") and c:GetScript("OnClick") and c:IsShown() then
            for _, r in ipairs({ c:GetRegions() }) do
                if r:IsObjectType("FontString") and r:GetText() == want then return c end
            end
        end
        local sub = findBtn(c, want)
        if sub then return sub end
    end
end
local targets = {
    { "姓名板", "常规" },
    { "大秘境工具", "打断追踪器" },
    { "体验优化", "位移警报" },
}
local badAlpha = 0
for _, pair in ipairs(targets) do
    local mb = findBtn(sidebar, pair[1])
    if mb then
        mb:Click()
        local tb = findBtn(tabBar, pair[2])
        if tb then tb:Click() end
        local sc = EllesmereUIScrollFrame:GetScrollChild()
        for _, c in ipairs({ sc:GetChildren() }) do
            if c:IsShown() and c:GetEffectiveAlpha() < 0.9 then badAlpha = badAlpha + 1 end
        end
    end
end
local badErrs = {}
if ScriptErrorsFrame and ScriptErrorsFrame.errorData then
    for _, e in ipairs(ScriptErrorsFrame.errorData) do
        local m = tostring(type(e) == "table" and (e.message or e[1]) or e)
        if m:find("GetSpellInfo") or m:find("invalid interval curve") then
            badErrs[#badErrs + 1] = m:match("^[^\n]+") or m
        end
    end
end
return string.format("badAlpha=%d;badErrs=%d;%s", badAlpha, #badErrs, table.concat(badErrs, " | "))
'@
            if ($sweepProbe.data.eval_result -notmatch '^badAlpha=0;badErrs=0;') {
                throw "Page sweep found alpha or Lua regression: $($sweepProbe.data.eval_result)"
            }

            $proof = [pscustomobject]@{
                ok            = $true
                tooltip_probe = $ttProbe.data.eval_result
                ab_probe      = $abProbe.data.eval_result
                uf_probe      = $ufProbe.data.eval_result
                sweep_probe   = $sweepProbe.data.eval_result
                screenshots   = @($shotTT.data.png_path, $shotAB.data.png_path, $shotUF.data.png_path)
            }
            $path = Save-ProofJson -Name 'pages-tooltips.json' -Data $proof
            Write-Output "DRIVE PAGES & TOOLTIPS PASS -> $path"
        } finally {
            Stop-EllesmereSession -Exe $exe -SessionId $sid
        }
    }

    'cleanup' {
        $ledger = Get-SessionLedgerPath
        if (Test-Path $ledger) {
            $ids = @(Get-Content $ledger -Raw | ConvertFrom-Json)
            foreach ($id in $ids) {
                if ($id) { Stop-EllesmereSession -Exe $exe -SessionId $id }
            }
        }
        if (Test-Path $WorkDir) {
            Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $WorkDir
        }
        Write-Output "CLEANUP DONE (WorkDir removed, ProofDir preserved: $ProofDir)"
    }
}
