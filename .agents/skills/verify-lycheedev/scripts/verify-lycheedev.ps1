<#
.SYNOPSIS
    Verification harness for Lychee Dev CLI contracts, auth status, formal proofs, and cleanup.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateSet("doctor", "drive-contracts", "drive-auth", "drive-dd-pack", "drive-formal", "cleanup")]
    [string]$Action,

    [string]$Binary = "target/debug/lycheedev.exe",
    [string]$WorkDir = "",
    [string]$ProofDir = "",
    [ValidateSet("", "dd", "blackbox", "modus")]
    [string]$Platform = "",
    [string]$Account = "",
    [string]$Journal = "",
    [string]$TlaJar = ""
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..\..")).Path

function Resolve-Binary([string]$PathArg) {
    if ([System.IO.Path]::IsPathRooted($PathArg)) { return $PathArg }
    return (Join-Path $RepoRoot $PathArg)
}

function Resolve-TlaJar([string]$PathArg) {
    if (-not [string]::IsNullOrWhiteSpace($PathArg)) {
        if (Test-Path $PathArg) { return (Resolve-Path $PathArg).Path }
        return ""
    }
    $candidates = @(
        (Join-Path $env:LOCALAPPDATA "lycheedev\tools\tla2tools.jar"),
        (Join-Path $env:LOCALAPPDATA "wewe\tools\tla2tools.jar")
    )
    foreach ($candidate in $candidates) {
        if (Test-Path $candidate) { return $candidate }
    }
    return ""
}

function Ensure-Dir([string]$PathArg) {
    if (-not [string]::IsNullOrWhiteSpace($PathArg)) {
        New-Item -ItemType Directory -Force -Path $PathArg | Out-Null
    }
}

function Format-CliArg([string]$Value) {
    if ($Value -match '[\s"]') {
        return '"' + ($Value -replace '"', '\"') + '"'
    }
    return $Value
}

function Invoke-Cli([string]$Exe, [string[]]$CliArgs) {
    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $Exe
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    $psi.StandardErrorEncoding = [System.Text.Encoding]::UTF8
    foreach ($arg in $CliArgs) {
        [void]$psi.ArgumentList.Add($arg)
    }

    $proc = [System.Diagnostics.Process]::new()
    $proc.StartInfo = $psi
    try {
        [void]$proc.Start()
        $stdoutTask = $proc.StandardOutput.ReadToEndAsync()
        $stderrTask = $proc.StandardError.ReadToEndAsync()
        $proc.WaitForExit()
        $stdout = $stdoutTask.GetAwaiter().GetResult()
        $stderr = $stderrTask.GetAwaiter().GetResult()
        $formattedArgs = ($CliArgs | ForEach-Object { Format-CliArg $_ }) -join ' '
        return @{
            command   = "$(Format-CliArg $Exe) $formattedArgs"
            exit_code = $proc.ExitCode
            stdout    = $stdout.Trim()
            stderr    = $stderr.Trim()
        }
    } finally {
        $proc.Dispose()
    }
}

function Save-Proof([string]$Name, $Payload) {
    if ([string]::IsNullOrWhiteSpace($ProofDir)) { return }
    Ensure-Dir $ProofDir
    $dest = Join-Path $ProofDir $Name
    $json = $Payload | ConvertTo-Json -Depth 10
    [System.IO.File]::WriteAllText($dest, $json, (New-Object System.Text.UTF8Encoding($false)))
    Write-Host "[PROOF] $dest"
}

switch ($Action) {
    "doctor" {
        $exe = Resolve-Binary $Binary
        if (-not (Test-Path $exe)) {
            throw "Binary not found: $exe. Build with 'cargo build -p lychee-cli' first."
        }
        $rev = (& git -C $RepoRoot rev-parse --short HEAD 2>&1) | Out-String
        $desc = Invoke-Cli $exe @("describe")
        if ($desc.exit_code -ne 0) {
            throw "Doctor failed: 'describe' exited $($desc.exit_code): $($desc.stderr)"
        }
        $envelope = $desc.stdout | ConvertFrom-Json
        if ($envelope.schema -ne "lycheedev.result.v2" -or -not $envelope.ok) {
            throw "Doctor failed: unexpected describe envelope schema '$($envelope.schema)'"
        }
        $commandPaths = @($envelope.data.commands | ForEach-Object { $_.path })
        $publishEnabled = $commandPaths -contains "publish plan"
        $javaCmd = Get-Command java -ErrorAction SilentlyContinue
        $nccCmd = Get-Command ncc -ErrorAction SilentlyContinue
        $resolvedJar = Resolve-TlaJar $TlaJar
        $report = [ordered]@{
            feature         = "doctor"
            entry_point     = "describe"
            command         = $desc.command
            exit_code       = $desc.exit_code
            repo_root       = $RepoRoot
            git_rev         = $rev.Trim()
            binary          = $exe
            schema          = $envelope.schema
            command_count   = $commandPaths.Count
            publish_enabled = $publishEnabled
            java_present    = ($null -ne $javaCmd)
            ncc_present     = ($null -ne $nccCmd)
            tla_jar         = (-not [string]::IsNullOrWhiteSpace($resolvedJar))
            tla_jar_path    = $resolvedJar
            checked_at      = (Get-Date).ToString("o")
        }
        Save-Proof "doctor.json" $report
        Write-Host ("[DOCTOR OK] binary={0} rev={1} schema={2} commands={3} publish={4} java={5} ncc={6} tla={7}" -f `
            $exe, $report.git_rev, $report.schema, $report.command_count, $report.publish_enabled, `
            $report.java_present, $report.ncc_present, $report.tla_jar)
    }

    "drive-contracts" {
        if ([string]::IsNullOrWhiteSpace($WorkDir)) {
            throw "-WorkDir is required for drive-contracts"
        }
        $exe = Resolve-Binary $Binary
        Ensure-Dir $WorkDir
        $journalDir = Join-Path $WorkDir "journal"
        $reqPath = Join-Path $WorkDir "plan-request.json"
        $ddCfgPath = Join-Path $WorkDir "plan-config.json"
        $cfCfgPath = Join-Path $WorkDir "invalid-id-config.json"

        $req = @{
            op_id    = "verify-plan-zero-io"
            platform = "dd"
            action   = "create"
            target   = @{ project = "10001"; resource = "weak_aura" }
            artifact = (Join-Path $WorkDir "sample.txt")
            metadata = @{ name = "VerifyPlan"; version = "1"; game_type = 10001; is_public = $false }
        }
        [System.IO.File]::WriteAllText((Join-Path $WorkDir "sample.txt"), "!WA:2!verify-plan", (New-Object System.Text.UTF8Encoding($false)))
        [System.IO.File]::WriteAllText($reqPath, ($req | ConvertTo-Json -Depth 6), (New-Object System.Text.UTF8Encoding($false)))
        [System.IO.File]::WriteAllText($ddCfgPath, (@{ platform = "dd"; author = "1" } | ConvertTo-Json -Depth 4), (New-Object System.Text.UTF8Encoding($false)))
        [System.IO.File]::WriteAllText($cfCfgPath, (@{ platform = "curseforge"; account = "1" } | ConvertTo-Json -Depth 4), (New-Object System.Text.UTF8Encoding($false)))

        $catalog = Invoke-Cli $exe @("describe")
        if ($catalog.exit_code -ne 0) { throw "describe failed (exit $($catalog.exit_code)): $($catalog.stderr)" }
        $catalogEnv = $catalog.stdout | ConvertFrom-Json
        if ($catalogEnv.schema -ne "lycheedev.result.v2" -or -not $catalogEnv.ok) {
            throw "describe returned unexpected envelope: $($catalog.stdout)"
        }

        $desc = Invoke-Cli $exe @("describe", "publish", "plan")
        if ($desc.exit_code -ne 0) { throw "describe publish plan failed (exit $($desc.exit_code)): $($desc.stderr)" }
        $descEnv = $desc.stdout | ConvertFrom-Json
        if ($descEnv.schema -ne "lycheedev.result.v2" -or -not $descEnv.ok) {
            throw "describe publish plan returned unexpected envelope: $($desc.stdout)"
        }

        $plan = Invoke-Cli $exe @("publish", "plan", "--request", $reqPath, "--config", $ddCfgPath, "--journal", $journalDir)
        $journalCreatedAfterPlan = Test-Path $journalDir
        if ($plan.exit_code -ne 0) { throw "publish plan failed (exit $($plan.exit_code)): $($plan.stdout)" }
        $planEnv = $plan.stdout | ConvertFrom-Json
        if ($planEnv.schema -ne "lycheedev.result.v2" -or -not $planEnv.ok -or $planEnv.data.operation.state -ne "planned") {
            throw "publish plan returned unexpected envelope: $($plan.stdout)"
        }
        if ($journalCreatedAfterPlan) {
            throw "publish plan created journal directory (violates zero-IO contract)"
        }

        $badArg = Invoke-Cli $exe @("publish", "status", "--op-id", "bad id with spaces", "--config", $cfCfgPath, "--journal", $journalDir)
        $journalCreatedAfterStatus = Test-Path $journalDir
        if ($badArg.exit_code -ne 2) {
            throw "invalid op-id expected exit 2, got $($badArg.exit_code): $($badArg.stdout) $($badArg.stderr)"
        }
        $badArgEnv = $badArg.stdout | ConvertFrom-Json
        if ($badArgEnv.schema -ne "lycheedev.result.v2" -or $badArgEnv.ok -or ($badArgEnv.error.message -notmatch "invalid operation ID")) {
            throw "invalid op-id did not hit journal ID validation: $($badArg.stdout)"
        }
        if ($journalCreatedAfterStatus) {
            throw "invalid op-id status created journal directory unexpectedly"
        }

        $proof = [ordered]@{
            feature          = "cli-contracts"
            entry_points     = @("describe", "describe publish plan", "publish plan", "publish status (invalid op-id)")
            commands         = @($catalog.command, $desc.command, $plan.command, $badArg.command)
            describe_exit    = $desc.exit_code
            plan_exit        = $plan.exit_code
            plan_envelope    = $planEnv
            journal_created  = $journalCreatedAfterPlan
            invalid_id_exit  = $badArg.exit_code
            invalid_id_error = $badArgEnv.error
        }
        Save-Proof "cli-contracts.json" $proof
        Write-Host "[PASS] cli-contracts | describe=0 plan=0 journal_created=$journalCreatedAfterPlan invalid_id_exit=2"
    }

    "drive-auth" {
        if ([string]::IsNullOrWhiteSpace($Platform) -or [string]::IsNullOrWhiteSpace($Account)) {
            throw "-Platform <dd|blackbox|modus> and -Account <id> are required for drive-auth"
        }
        $exe = Resolve-Binary $Binary
        $cliArgs = @("publish", "auth-status", "--platform", $Platform, "--account", $Account)
        if (-not [string]::IsNullOrWhiteSpace($Journal)) {
            $cliArgs += @("--journal", $Journal)
        }
        $res = Invoke-Cli $exe $cliArgs
        $parsed = $null
        if (-not [string]::IsNullOrWhiteSpace($res.stdout)) {
            $parsed = $res.stdout | ConvertFrom-Json
        }
        if ($res.exit_code -ne 0 -or -not $parsed -or $parsed.schema -ne "lycheedev.result.v2" -or -not $parsed.ok) {
            throw "publish auth-status failed (exit $($res.exit_code)): $($res.stdout) $($res.stderr)"
        }
        $proof = [ordered]@{
            feature       = "publish-auth"
            entry_point   = "publish auth-status"
            command       = $res.command
            exit_code     = $res.exit_code
            schema        = $parsed.schema
            platform      = $parsed.data.platform
            account       = $parsed.data.account
            authenticated = $parsed.data.authenticated
            expires_at    = $parsed.data.expires_at
            detail        = $parsed.data.detail
        }
        Save-Proof "publish-auth-$Platform.json" $proof
        Write-Host ("[PASS] publish-auth | platform={0} account={1} authenticated={2}" -f `
            $proof.platform, $proof.account, $proof.authenticated)
    }

    "drive-dd-pack" {
        if ([string]::IsNullOrWhiteSpace($WorkDir)) {
            throw "-WorkDir is required for drive-dd-pack"
        }
        $exe = Resolve-Binary $Binary
        Ensure-Dir $WorkDir
        $wowRoot = Join-Path $WorkDir "World of Warcraft"
        $flavorRoot = Join-Path $wowRoot "_forever_"
        $addonDir = Join-Path $flavorRoot "Interface\AddOns\VerifyAddon"
        $matDir = Join-Path $flavorRoot "Interface\Textures"
        $fontsDir = Join-Path $flavorRoot "Fonts"
        $roleDir = Join-Path $flavorRoot "WTF\Account\VERIFY#1\白银之手\测试角色"
        Ensure-Dir $addonDir
        Ensure-Dir $matDir
        Ensure-Dir $fontsDir
        Ensure-Dir $roleDir
        $utf8 = New-Object System.Text.UTF8Encoding($false)
        [System.IO.File]::WriteAllText((Join-Path $addonDir "VerifyAddon.toc"), "## Interface: 16001`n## Title: VerifyAddon`nmain.lua`n", $utf8)
        [System.IO.File]::WriteAllText((Join-Path $addonDir "main.lua"), "-- verify`n", $utf8)
        [System.IO.File]::WriteAllText((Join-Path $matDir "panel.txt"), "verify-material", $utf8)
        [System.IO.File]::WriteAllText((Join-Path $fontsDir "Verify.ttf"), "verify-font", $utf8)
        [System.IO.File]::WriteAllText((Join-Path $flavorRoot "WTF\Config.wtf"), "SET portal `"CN`"`n", $utf8)
        [System.IO.File]::WriteAllText((Join-Path $roleDir "layout.txt"), "verify-wtf", $utf8)

        $descPack = Invoke-Cli $exe @("--no-daemon", "describe", "publish", "backup-pack")
        if ($descPack.exit_code -ne 0) { throw "describe publish backup-pack failed: $($descPack.stdout) $($descPack.stderr)" }

        $scan = Invoke-Cli $exe @("--no-daemon", "publish", "backup-pack", "--root", $flavorRoot, "--scan-only")
        if ($scan.exit_code -ne 0) { throw "publish backup-pack --scan-only failed: $($scan.stdout) $($scan.stderr)" }
        $scanEnv = $scan.stdout | ConvertFrom-Json
        if (-not $scanEnv.ok -or $scanEnv.data.kind -ne "scan" -or ($scanEnv.data.addons -notcontains "VerifyAddon")) {
            throw "unexpected scan result: $($scan.stdout)"
        }

        $escapePath = Join-Path $flavorRoot "escape.zip"
        $guard = Invoke-Cli $exe @("--no-daemon", "publish", "backup-pack", "--root", $flavorRoot, "--game-type", "7", "--all", "--output", $escapePath)
        if ($guard.exit_code -ne 4 -or (Test-Path $escapePath)) {
            throw "game-root containment guard failed: exit=$($guard.exit_code) exists=$(Test-Path $escapePath) out=$($guard.stdout)"
        }

        $packedZip = Join-Path $WorkDir "dd-forever-backup.zip"
        $pack = Invoke-Cli $exe @("--no-daemon", "publish", "backup-pack", "--root", $flavorRoot, "--game-type", "7", "--name", "VerifyDD", "--all", "--output", $packedZip)
        if ($pack.exit_code -ne 0) { throw "publish backup-pack failed: $($pack.stdout) $($pack.stderr)" }
        $packEnv = $pack.stdout | ConvertFrom-Json
        if (-not $packEnv.ok -or $packEnv.data.kind -ne "packed" -or -not (Test-Path $packedZip)) {
            throw "unexpected pack output: $($pack.stdout)"
        }

        $journalDir = Join-Path $WorkDir "dd-pack-journal"
        $ddCfg = Join-Path $WorkDir "dd-pack-config.json"
        $uploadReq = Join-Path $WorkDir "dd-upload-req.json"
        $swapReq = Join-Path $WorkDir "dd-swap-req.json"
        [System.IO.File]::WriteAllText($ddCfg, (@{ platform = "dd"; author = "1" } | ConvertTo-Json -Depth 4), $utf8)
        [System.IO.File]::WriteAllText($uploadReq, (@{
            op_id    = "verify-dd-backup-upload"
            platform = "dd"
            action   = "upload"
            target   = @{ project = "7"; resource = "backup" }
            artifact = $packedZip
            metadata = @{}
        } | ConvertTo-Json -Depth 6), $utf8)
        [System.IO.File]::WriteAllText($swapReq, (@{
            op_id    = "verify-dd-share-swap"
            platform = "dd"
            action   = "update"
            target   = @{ project = "7"; resource = "share"; id = "b34e067ccc6e4fc192e953b879b72c8a" }
            metadata = @{
                backup_sn         = "327d819e862c49dd9e1f2eb2e4a31572"
                title             = "Verify Forever UI"
                brief_desc        = "Verify swap"
                desc              = "<p>Verify swap</p>"
                need_buy          = $false
                unknown_addon_ids = @("VerifyAddon")
                material_names    = @("Textures")
                wtf_role_ids      = @("VERIFY#1/白银之手/测试角色")
            }
        } | ConvertTo-Json -Depth 6), $utf8)

        $uploadPlan = Invoke-Cli $exe @("--no-daemon", "publish", "plan", "--request", $uploadReq, "--config", $ddCfg, "--journal", $journalDir)
        if ($uploadPlan.exit_code -ne 0) { throw "DD backup upload plan failed: $($uploadPlan.stdout)" }
        $uploadPlanEnv = $uploadPlan.stdout | ConvertFrom-Json
        $blake3Matches = ($uploadPlanEnv.data.operation.artifact.blake3 -eq $packEnv.data.archive_blake3)
        if (-not $blake3Matches) {
            throw "BLAKE3 mismatch between backup-pack ($($packEnv.data.archive_blake3)) and publish plan ($($uploadPlanEnv.data.operation.artifact.blake3))"
        }

        $swapPlan = Invoke-Cli $exe @("--no-daemon", "publish", "plan", "--request", $swapReq, "--config", $ddCfg, "--journal", $journalDir)
        if ($swapPlan.exit_code -ne 0) { throw "DD share swap plan failed: $($swapPlan.stdout)" }
        $swapPlanEnv = $swapPlan.stdout | ConvertFrom-Json
        $journalCreated = Test-Path $journalDir
        if ($journalCreated) { throw "publish plan created journal directory (violates zero-IO contract)" }

        $proof = [ordered]@{
            feature              = "dd-backup-share"
            entry_points         = @("describe publish backup-pack", "publish backup-pack --scan-only", "publish backup-pack (game-root guard)", "publish backup-pack --all", "publish plan (dd backup upload)", "publish plan (dd share swap)")
            commands             = @($descPack.command, $scan.command, $guard.command, $pack.command, $uploadPlan.command, $swapPlan.command)
            scan_exit            = $scan.exit_code
            game_root_guard_exit = $guard.exit_code
            pack_exit            = $pack.exit_code
            archive_bytes        = $packEnv.data.archive_bytes
            archive_blake3       = $packEnv.data.archive_blake3
            upload_plan_exit     = $uploadPlan.exit_code
            blake3_matches       = $blake3Matches
            share_swap_plan_exit = $swapPlan.exit_code
            share_swap_state     = $swapPlanEnv.data.operation.state
            journal_created      = $journalCreated
        }
        Save-Proof "dd-backup-pack.json" $proof
        Write-Host "[PASS] dd-backup-pack | scan=0 guard=4 pack=0 upload_plan=0 blake3_match=$blake3Matches swap_plan=0 journal_created=$journalCreated"
    }

    "drive-formal" {
        $script = Join-Path $RepoRoot "scripts\verify-formal.ps1"
        $scriptArgs = @("-NoProfile", "-File", $script)
        if (-not [string]::IsNullOrWhiteSpace($TlaJar)) {
            $scriptArgs += @("-TlaJar", $TlaJar)
        }
        $out = & pwsh @scriptArgs 2>&1
        $code = $LASTEXITCODE
        $lines = @($out | ForEach-Object { $_.ToString() })
        if ($code -ne 0) {
            Write-Host ($lines -join "`n")
            throw "verify-formal.ps1 failed with exit code $code"
        }
        $passSpecs = @($lines | Where-Object { $_.StartsWith("[PASS]") })
        $passMuts = @($lines | Where-Object { $_.StartsWith("[MUT-RED OK]") })
        if ($passSpecs.Count -eq 0 -or $passMuts.Count -eq 0) {
            Write-Host ($lines -join "`n")
            throw "verify-formal.ps1 produced incomplete output (specs=$($passSpecs.Count), mutations=$($passMuts.Count))"
        }
        $proof = [ordered]@{
            feature          = "formal-verification"
            entry_point      = "pwsh -NoProfile -File scripts/verify-formal.ps1"
            exit_code        = $code
            specs_passed     = $passSpecs.Count
            mutations_caught = $passMuts.Count
            spec_lines       = $passSpecs
            mutation_lines   = $passMuts
        }
        Save-Proof "formal-verification.json" $proof
        Write-Host "[PASS] formal-verification | specs=$($passSpecs.Count) mutations=$($passMuts.Count)"
    }

    "cleanup" {
        if ([string]::IsNullOrWhiteSpace($WorkDir)) {
            throw "-WorkDir is required for cleanup"
        }
        if (-not [string]::IsNullOrWhiteSpace($ProofDir)) {
            $fullWork = [System.IO.Path]::GetFullPath($WorkDir).TrimEnd('\')
            $fullProof = [System.IO.Path]::GetFullPath($ProofDir).TrimEnd('\')
            $same = $fullProof.Equals($fullWork, [System.StringComparison]::OrdinalIgnoreCase)
            $inside = $fullProof.StartsWith($fullWork + "\", [System.StringComparison]::OrdinalIgnoreCase)
            if ($same -or $inside) {
                throw "Refusing cleanup: ProofDir ($fullProof) is inside WorkDir ($fullWork)"
            }
        }
        if (Test-Path $WorkDir) {
            Remove-Item -Recurse -Force $WorkDir
        }
        $proofCount = if (-not [string]::IsNullOrWhiteSpace($ProofDir) -and (Test-Path $ProofDir)) {
            (Get-ChildItem -Path $ProofDir -File).Count
        } else {
            0
        }
        Write-Host "[CLEANUP OK] removed=$WorkDir proof_files_preserved=$proofCount"
    }
}
