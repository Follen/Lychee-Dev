<#
.SYNOPSIS
    Verification harness for Lychee Dev CLI contracts, auth status, formal proofs, and cleanup.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateSet("doctor", "drive-contracts", "drive-auth", "drive-formal", "cleanup")]
    [string]$Action,

    [string]$Binary = "target/debug/lycheedev.exe",
    [string]$WorkDir = "",
    [string]$ProofDir = "",
    [ValidateSet("", "dd", "blackbox", "modus")]
    [string]$Platform = "",
    [string]$Account = ""
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..\..")).Path

function Resolve-Binary([string]$PathArg) {
    if ([System.IO.Path]::IsPathRooted($PathArg)) { return $PathArg }
    return (Join-Path $RepoRoot $PathArg)
}

function Ensure-Dir([string]$PathArg) {
    if (-not [string]::IsNullOrWhiteSpace($PathArg)) {
        New-Item -ItemType Directory -Force -Path $PathArg | Out-Null
    }
}

function Invoke-Cli([string]$Exe, [string[]]$CliArgs) {
    $stdoutFile = [System.IO.Path]::GetTempFileName()
    $stderrFile = [System.IO.Path]::GetTempFileName()
    try {
        $proc = Start-Process -FilePath $Exe -ArgumentList $CliArgs -NoNewWindow -Wait -PassThru `
            -RedirectStandardOutput $stdoutFile -RedirectStandardError $stderrFile
        $stdout = if (Test-Path $stdoutFile) { [System.IO.File]::ReadAllText($stdoutFile) } else { "" }
        $stderr = if (Test-Path $stderrFile) { [System.IO.File]::ReadAllText($stderrFile) } else { "" }
        return @{
            command   = "$Exe $($CliArgs -join ' ')"
            exit_code = $proc.ExitCode
            stdout    = $stdout.Trim()
            stderr    = $stderr.Trim()
        }
    } finally {
        Remove-Item -Force -ErrorAction SilentlyContinue $stdoutFile, $stderrFile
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
        $desc = Invoke-Cli $exe @("describe", "publish", "plan")
        if ($desc.exit_code -ne 0) {
            throw "Doctor failed: 'describe publish plan' exited $($desc.exit_code): $($desc.stderr)"
        }
        $envelope = $desc.stdout | ConvertFrom-Json
        if ($envelope.schema -ne "lycheedev.result.v2" -or -not $envelope.ok) {
            throw "Doctor failed: unexpected describe envelope schema '$($envelope.schema)'"
        }
        $tlaJar = Join-Path $env:LOCALAPPDATA "lycheedev\tools\tla2tools.jar"
        $nccCmd = Get-Command ncc -ErrorAction SilentlyContinue
        $report = [ordered]@{
            feature      = "doctor"
            repo_root    = $RepoRoot
            git_rev      = $rev.Trim()
            binary       = $exe
            schema       = $envelope.schema
            ncc_present  = ($null -ne $nccCmd)
            tla_jar      = (Test-Path $tlaJar)
            checked_at   = (Get-Date).ToString("o")
        }
        Save-Proof "doctor.json" $report
        Write-Host "[DOCTOR OK] binary=$exe rev=$($report.git_rev) schema=$($report.schema) ncc=$($report.ncc_present) tla=$($report.tla_jar)"
    }

    "drive-contracts" {
        if ([string]::IsNullOrWhiteSpace($WorkDir)) {
            throw "-WorkDir is required for drive-contracts"
        }
        $exe = Resolve-Binary $Binary
        Ensure-Dir $WorkDir
        $journalDir = Join-Path $WorkDir "journal"
        $reqPath = Join-Path $WorkDir "plan-request.json"
        $cfgPath = Join-Path $WorkDir "plan-config.json"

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
        [System.IO.File]::WriteAllText($cfgPath, (@{ platform = "dd"; author = "1" } | ConvertTo-Json -Depth 4), (New-Object System.Text.UTF8Encoding($false)))

        $desc = Invoke-Cli $exe @("describe", "publish", "plan")
        $plan = Invoke-Cli $exe @("publish", "plan", "--request", $reqPath, "--config", $cfgPath, "--journal", $journalDir)
        $badArg = Invoke-Cli $exe @("publish", "status", "--op-id", "bad id with spaces", "--config", $cfgPath, "--journal", $journalDir)

        $journalCreated = Test-Path $journalDir
        if ($desc.exit_code -ne 0) { throw "describe publish plan failed (exit $($desc.exit_code))" }
        if ($plan.exit_code -ne 0) { throw "publish plan failed (exit $($plan.exit_code)): $($plan.stdout)" }
        if ($journalCreated) { throw "publish plan created journal directory (violates zero-IO contract)" }
        if ($badArg.exit_code -ne 2) { throw "invalid op-id expected exit 2, got $($badArg.exit_code)" }

        $proof = [ordered]@{
            feature         = "cli-contracts"
            entry_points    = @("describe publish plan", "publish plan", "publish status (invalid op-id)")
            describe_exit   = $desc.exit_code
            plan_exit       = $plan.exit_code
            plan_envelope   = ($plan.stdout | ConvertFrom-Json)
            journal_created = $journalCreated
            invalid_id_exit = $badArg.exit_code
        }
        Save-Proof "cli-contracts.json" $proof
        Write-Host "[PASS] cli-contracts | describe=0 plan=0 journal_created=$journalCreated invalid_id_exit=2"
    }

    "drive-auth" {
        if ([string]::IsNullOrWhiteSpace($Platform) -or [string]::IsNullOrWhiteSpace($Account)) {
            throw "-Platform <dd|blackbox|modus> and -Account <id> are required for drive-auth"
        }
        $exe = Resolve-Binary $Binary
        $res = Invoke-Cli $exe @("publish", "auth-status", "--platform", $Platform, "--account", $Account)
        $parsed = $null
        if (-not [string]::IsNullOrWhiteSpace($res.stdout)) {
            $parsed = $res.stdout | ConvertFrom-Json
        }
        if ($res.exit_code -ne 0 -or -not $parsed -or -not $parsed.ok) {
            throw "publish auth-status failed (exit $($res.exit_code)): $($res.stdout)"
        }
        $proof = [ordered]@{
            feature       = "publish-auth"
            entry_point   = "publish auth-status --platform $Platform --account $Account"
            exit_code     = $res.exit_code
            platform      = $parsed.data.platform
            account       = $parsed.data.account
            authenticated = $parsed.data.authenticated
            expires_at    = $parsed.data.expires_at
        }
        Save-Proof "publish-auth-$Platform.json" $proof
        Write-Host ("[PASS] publish-auth | platform={0} account={1} authenticated={2}" -f `
            $proof.platform, $proof.account, $proof.authenticated)
    }

    "drive-formal" {
        $script = Join-Path $RepoRoot "scripts\verify-formal.ps1"
        $out = & pwsh -NoProfile -File $script 2>&1
        $code = $LASTEXITCODE
        $lines = @($out | ForEach-Object { $_.ToString() })
        if ($code -ne 0) {
            Write-Host ($lines -join "`n")
            throw "verify-formal.ps1 failed with exit code $code"
        }
        $passSpecs = @($lines | Where-Object { $_.StartsWith("[PASS]") })
        $passMuts = @($lines | Where-Object { $_.StartsWith("[MUT-RED OK]") })
        $proof = [ordered]@{
            feature         = "formal-verification"
            entry_point     = "pwsh -NoProfile -File scripts/verify-formal.ps1"
            exit_code       = $code
            specs_passed    = $passSpecs.Count
            mutations_caught = $passMuts.Count
            spec_lines      = $passSpecs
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
            if ($fullProof -eq $fullWork -or $fullProof.StartsWith($fullWork + "\")) {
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
