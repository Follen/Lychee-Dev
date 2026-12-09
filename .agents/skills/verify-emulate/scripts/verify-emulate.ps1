#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateSet('doctor', 'drive-slice', 'drive-replay', 'drive-visual-diff', 'cleanup')]
    [string]$Action,
    [string]$WorkDir = (Join-Path $env:TEMP 'lychee-emulate-verify-work'),
    [string]$ProofDir = (Join-Path $env:TEMP 'lychee-emulate-verify-proof'),
    [string]$Binary
)

$ErrorActionPreference = 'Stop'
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot '..\..\..\..')
if (-not $Binary) {
    $Binary = Join-Path $RepoRoot 'target\debug\lycheedev.exe'
}
if (-not (Test-Path -LiteralPath $Binary)) {
    throw "Binary not found at $Binary. Run 'cargo build -p lychee-cli' first."
}

$WorkFull = [IO.Path]::GetFullPath($WorkDir)
$ProofFull = [IO.Path]::GetFullPath($ProofDir)
if ($ProofFull.StartsWith($WorkFull, [StringComparison]::OrdinalIgnoreCase)) {
    throw "ProofDir ($ProofFull) must be strictly outside WorkDir ($WorkFull) so cleanup never deletes proof."
}

New-Item -ItemType Directory -Force -Path $WorkFull | Out-Null
New-Item -ItemType Directory -Force -Path $ProofFull | Out-Null

$SessionsLog = Join-Path $WorkFull 'sessions.txt'

function Invoke-Lychee {
    param(
        [string[]]$CliArgs,
        [string]$HomeDir = (Join-Path $WorkFull 'home'),
        [int[]]$AllowedExitCodes = @(0)
    )
    $prevHome = $env:LYCHEEDEV_HOME
    $prevCache = $env:LYCHEEDEV_CACHE_DIR
    $prevWow = $env:LYCHEEDEV_WOW_ROOT
    $prevOff = $env:LYCHEEDEV_OFFLINE
    try {
        $env:LYCHEEDEV_HOME = $HomeDir
        $env:LYCHEEDEV_CACHE_DIR = Join-Path $HomeDir 'cache'
        $env:LYCHEEDEV_WOW_ROOT = ''
        $env:LYCHEEDEV_OFFLINE = '1'
        $stdout = & $Binary @CliArgs
        $code = $LASTEXITCODE
        if ($AllowedExitCodes -notcontains $code) {
            throw "Command failed (exit $code): lycheedev $($CliArgs -join ' ')`n$stdout"
        }
        $raw = ($stdout -join "`n")
        return [pscustomobject]@{
            ExitCode = $code
            Raw      = $raw
            Json     = ($raw | ConvertFrom-Json)
        }
    } finally {
        $env:LYCHEEDEV_HOME = $prevHome
        $env:LYCHEEDEV_CACHE_DIR = $prevCache
        $env:LYCHEEDEV_WOW_ROOT = $prevWow
        $env:LYCHEEDEV_OFFLINE = $prevOff
    }
}

switch ($Action) {
    'doctor' {
        $res = Invoke-Lychee -CliArgs @('emulate', 'inspect', '--kind', 'doctor')
        Set-Content -Path (Join-Path $ProofFull 'doctor.json') -Value $res.Raw -Encoding utf8
        $checks = $res.Json.data.payload.runtime_checks
        if (-not ($checks.'d3dcompiler_47.dll' -and $checks.'icu.dll' -and $checks.'d3d10warp.dll')) {
            throw "Required Windows System32 runtime DLL missing: $($res.Raw)"
        }
        Write-Host "PASS doctor -> $(Join-Path $ProofFull 'doctor.json')"
    }

    'drive-slice' {
        $addonDir = Join-Path $RepoRoot 'addon'
        $sid = "verify_$PID_$(Get-Date -Format 'HHmmss')"
        Add-Content -Path $SessionsLog -Value $sid -Encoding utf8

        $started = Invoke-Lychee -CliArgs @(
            'emulate', 'start',
            '--session', $sid,
            '--addon', $addonDir,
            '--channel', 'retail',
            '--viewport', '2560x1440',
            '--ui-scale', '1.0',
            '--locale', 'zhCN'
        )
        Set-Content -Path (Join-Path $ProofFull 'slice-start.json') -Value $started.Raw -Encoding utf8

        $apply1 = Invoke-Lychee -CliArgs @(
            'emulate', 'apply',
            '--session', $sid,
            '--request-id', 'req-events-1',
            '--if-revision', '0',
            '--slash', '/dev',
            '--eval', "LycheeDevInternal.Workbench.ShowPage('events')",
            '--actions-json', '[{"op":"set_unit_health","unit":"player","current":73,"max":100},{"op":"step_frames","frames":12}]'
        )
        Set-Content -Path (Join-Path $ProofFull 'slice-apply.json') -Value $apply1.Raw -Encoding utf8
        if ($apply1.Json.data.eval_result -ne 'true') {
            throw "Expected ShowPage('events') == true, got $($apply1.Json.data.eval_result)"
        }

        # Idempotent replay check
        $replay = Invoke-Lychee -CliArgs @(
            'emulate', 'apply',
            '--session', $sid,
            '--request-id', 'req-events-1',
            '--if-revision', '0',
            '--slash', '/dev',
            '--eval', "LycheeDevInternal.Workbench.ShowPage('events')",
            '--actions-json', '[{"op":"set_unit_health","unit":"player","current":73,"max":100},{"op":"step_frames","frames":12}]'
        )
        Set-Content -Path (Join-Path $ProofFull 'slice-replay.json') -Value $replay.Raw -Encoding utf8
        if ($replay.Json.data.journal_revision -ne $apply1.Json.data.journal_revision) {
            throw "Idempotent replay advanced revision unexpectedly"
        }

        # Stale revision rejection check (expect exit 4)
        $stale = Invoke-Lychee -CliArgs @(
            'emulate', 'apply',
            '--session', $sid,
            '--request-id', 'req-stale-2',
            '--if-revision', '0',
            '--eval', '1+1'
        ) -AllowedExitCodes @(4)
        Set-Content -Path (Join-Path $ProofFull 'slice-stale-conflict.json') -Value $stale.Raw -Encoding utf8

        # Admin restricted probe check
        $probe = Invoke-Lychee -CliArgs @(
            'emulate', 'inspect',
            '--session', $sid,
            '--kind', 'admin',
            '--probe', "UnitHealth('player')"
        )
        Set-Content -Path (Join-Path $ProofFull 'slice-inspect-admin.json') -Value $probe.Raw -Encoding utf8
        if ($probe.Json.data.payload.result -ne '73') {
            throw "Expected UnitHealth('player') == 73, got $($probe.Json.data.payload.result)"
        }

        # Two deterministic 2560x1440 WARP captures + visual-diff
        $refPng = Join-Path $ProofFull 'events-2560x1440-ref.png'
        $candPng = Join-Path $ProofFull 'events-2560x1440-cand.png'
        $s1 = Invoke-Lychee -CliArgs @('emulate', 'screenshot', '--session', $sid, '--adapter', 'warp', '--out', $refPng)
        $s2 = Invoke-Lychee -CliArgs @('emulate', 'screenshot', '--session', $sid, '--adapter', 'warp', '--out', $candPng)
        if ($s1.Json.data.manifest.pixel_sha256 -ne $s2.Json.data.manifest.pixel_sha256) {
            throw "Non-deterministic WARP screenshot digest"
        }

        $heatmap = Join-Path $ProofFull 'visual-diff-heatmap.png'
        $diff = Invoke-Lychee -CliArgs @(
            'emulate', 'visual-diff',
            '--reference', $refPng,
            '--candidate', $candPng,
            '--heatmap', $heatmap
        )
        Set-Content -Path (Join-Path $ProofFull 'visual-diff-pass.json') -Value $diff.Raw -Encoding utf8
        if (-not ($diff.Json.data.comparable -and $diff.Json.data.passed)) {
            throw "Expected identical captures visual-diff to pass"
        }

        Write-Host "PASS drive-slice (session=$sid, pixel_sha256=$($s1.Json.data.manifest.pixel_sha256))"
    }

    'drive-replay' {
        $addonDir = Join-Path $RepoRoot 'addon'
        $runs = @()
        $replayActions = '[{"op":"set_unit_health","unit":"player","current":512000,"max":1000000},{"op":"set_combat","in_combat":true},{"op":"step_frames","frames":12}]'
        for ($i = 1; $i -le 3; $i++) {
            $isoHome = Join-Path $WorkFull "replay-home-$i"
            New-Item -ItemType Directory -Force -Path $isoHome | Out-Null
            $res = Invoke-Lychee -HomeDir $isoHome -CliArgs @(
                'emulate', 'run',
                '--addon', $addonDir,
                '--channel', 'retail',
                '--viewport', '2560x1440',
                '--ui-scale', '1.0',
                '--slash', '/dev',
                '--eval', "LycheeDevInternal.Workbench.ShowPage('events'); return type(A_Admin)",
                '--actions-json', $replayActions
            )
            $entries = @(Get-ChildItem -Path $isoHome -Force)
            if ($entries.Count -ne 0) {
                throw "emulate run wrote unexpected files to $isoHome"
            }
            if ($res.Json.data.eval_result -ne 'nil') {
                throw "A_Admin leaked in replay process $i"
            }
            $runs += $res.Json.data
        }
        if ($runs[0].status.world_hash -ne $runs[1].status.world_hash -or
            $runs[1].status.world_hash -ne $runs[2].status.world_hash -or
            $runs[0].status.scene_hash -ne $runs[1].status.scene_hash -or
            $runs[1].status.scene_hash -ne $runs[2].status.scene_hash -or
            $runs[0].status.event_trace_hash -ne $runs[1].status.event_trace_hash -or
            $runs[1].status.event_trace_hash -ne $runs[2].status.event_trace_hash) {
            throw "3-process replay hashes diverged"
        }
        ($runs | ConvertTo-Json -Depth 10) | Set-Content -Path (Join-Path $ProofFull 'replay-3proc.json') -Encoding utf8
        Write-Host "PASS drive-replay (3 procs identical scene_hash=$($runs[0].status.scene_hash), event_trace_hash=$($runs[0].status.event_trace_hash), 0 files written)"
    }

    'drive-visual-diff' {
        $refPng = Join-Path $ProofFull 'events-2560x1440-ref.png'
        $refManifest = "$refPng.manifest.json"
        if (-not (Test-Path -LiteralPath $refPng)) {
            throw "Run -Action drive-slice first to produce $refPng"
        }
        $faultPng = Join-Path $WorkFull 'fault-cand.png'
        $faultManifest = "$faultPng.manifest.json"
        Copy-Item -Force $refManifest $faultManifest
        # Inject a 120x120 bright red block into a copy of the candidate PNG so mismatch > 0.1% flat tolerance
        @'
import sys
from PIL import Image
src, dst = sys.argv[1], sys.argv[2]
im = Image.open(src).convert("RGBA")
for y in range(200, 320):
    for x in range(200, 320):
        im.putpixel((x, y), (255, 0, 0, 255))
im.save(dst)
'@ | python - $refPng $faultPng
        if ($LASTEXITCODE -ne 0) {
            # Fallback if Pillow not installed: mutate via .NET System.Drawing
            Add-Type -AssemblyName System.Drawing
            $bmp = [System.Drawing.Bitmap]::new($refPng)
            try {
                for ($y = 200; $y -lt 320; $y++) {
                    for ($x = 200; $x -lt 320; $x++) {
                        $bmp.SetPixel($x, $y, [System.Drawing.Color]::FromArgb(255, 255, 0, 0))
                    }
                }
                $bmp.Save($faultPng, [System.Drawing.Imaging.ImageFormat]::Png)
            } finally {
                $bmp.Dispose()
            }
        }
        $faultDiff = Invoke-Lychee -CliArgs @(
            'emulate', 'visual-diff',
            '--reference', $refPng,
            '--candidate', $faultPng
        )
        Set-Content -Path (Join-Path $ProofFull 'visual-diff-fault.json') -Value $faultDiff.Raw -Encoding utf8
        if ($faultDiff.Json.data.passed) {
            throw "Expected injected pixel fault to FAIL visual-diff"
        }
        Write-Host "PASS drive-visual-diff negative fault rejected (different=$($faultDiff.Json.data.regions[0].different))"
    }

    'cleanup' {
        if (Test-Path -LiteralPath $SessionsLog) {
            $sids = Get-Content -Path $SessionsLog | Where-Object { $_ -and $_.Trim() -ne '' } | Select-Object -Unique
            foreach ($sid in $sids) {
                try {
                    Invoke-Lychee -CliArgs @('emulate', 'stop', '--session', $sid.Trim(), '--force') -AllowedExitCodes @(0, 3, 4, 5) | Out-Null
                } catch {
                    Write-Warning "Stop session $sid warning: $_"
                }
            }
        }
        if (Test-Path -LiteralPath $WorkFull) {
            Remove-Item -Recurse -Force -LiteralPath $WorkFull
        }
        Write-Host "PASS cleanup (removed $WorkFull; preserved $ProofFull)"
    }
}
