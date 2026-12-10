# Session helpers share the caller's isolated home, proof directory and binary.
function Send-CanvasEscape($started, $label) {
    if (!('EmulateVerify.Window' -as [type])) {
        Add-Type -Namespace EmulateVerify -Name Window -MemberDefinition @"
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
[DllImport("user32.dll")] public static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
"@
    }
    $process = Get-Process -Id $started.pid
    $root = $process.MainWindowHandle
    $canvas = [EmulateVerify.Window]::FindWindowEx($root,0,'LycheeEmulateWorkbench','Canvas')
    Check ($root -ne 0 -and $canvas -ne 0 -and [EmulateVerify.Window]::IsWindowVisible($canvas) -and $process.MainWindowTitle.EndsWith($started.session_id)) 'Expected visible Win32 canvas belonging to the started host'
    $down = [EmulateVerify.Window]::PostMessage($canvas,0x100,27,0x00010001)
    $up = [EmulateVerify.Window]::PostMessage($canvas,0x101,27,[IntPtr](-1073676287))
    Check ($down -and $up) 'Native Escape key messages failed'
    Save-Json "$label-window.json" @{ pid=$started.pid; title=$process.MainWindowTitle; hwnd=$root.ToInt64(); canvas=$canvas.ToInt64(); visible=$true; key='VK_ESCAPE'; key_down=$down; key_up=$up }
}
function Get-Capture($sid, $name) {
    $png = Join-Path $proof "$name.png"
    $out = Invoke-Emu @('screenshot','--session',$sid,'--adapter','warp','--out',$png) "$name-capture"
    $m = Get-Content -LiteralPath "$png.manifest.json" -Raw | ConvertFrom-Json
    Check (($m.viewport -join 'x') -eq '2560x1440' -and $m.ui_scale -eq 1 -and $m.pixel_sha256 -match '^[a-f0-9]{64}$' -and $m.pixel_sha256 -ceq $out.manifest.pixel_sha256) "Invalid screenshot manifest for $name"
    Add-Type -AssemblyName System.Drawing
    $bitmap = [Drawing.Bitmap]::new($png)
    try { Check ($bitmap.Width -eq 2560 -and $bitmap.Height -eq 1440) "Invalid PNG dimensions for $name" } finally { $bitmap.Dispose() }
    Check ($m.missing_assets -is [array] -and !$m.missing_assets.Count) "Unresolved textures in $png.manifest.json"
    return $png
}
function Compare-Captures($ref, $candidate, $name) {
    $diff = Invoke-Emu @('visual-diff','--reference',$ref,'--candidate',$candidate,'--heatmap',(Join-Path $proof "$name-heatmap.png")) $name
    Check ($diff.comparable -and $diff.passed) "WARP captures differed. See $name.json"
}
function Test-PixelFault {
    Add-Type -AssemblyName System.Drawing
    $ref = Join-Path $proof 'events-2560x1440-ref.png'
    $fault = Join-Path $work 'fault.png'
    Copy-Item -LiteralPath "$ref.manifest.json" -Destination "$fault.manifest.json" -Force
    $bmp = [Drawing.Bitmap]::new($ref)
    try {
        $g = [Drawing.Graphics]::FromImage($bmp)
        try { $g.FillRectangle([Drawing.Brushes]::Red,200,200,120,120) } finally { $g.Dispose() }
        $bmp.Save($fault,[Drawing.Imaging.ImageFormat]::Png)
    } finally { $bmp.Dispose() }
    $diff = Invoke-Emu @('visual-diff','--reference',$ref,'--candidate',$fault) 'visual-diff-fault'
    Check ($diff.comparable -and !$diff.passed -and $diff.regions[0].different -gt 0) 'Pixel corruption did not fail the comparable image check'
}
function Invoke-CheckedApply($sid, $name, $arguments) {
    $data = Invoke-Emu (@('apply','--session',$sid,'--request-id',$name) + $arguments) $name
    Check ($data.eval_result -ceq 'true' -and $data.receipt.lua_errors -is [array] -and !$data.receipt.lua_errors.Count) "Apply $name returned $($data.eval_result) with Lua errors $($data.receipt.lua_errors)"
    return $data
}
function Test-RurutiaLauncher($sid, $label) {
    $icon = (Invoke-Emu @('inspect','--session',$sid,'--kind','frame','--target','LibDBIcon10_RurutiaSuite') "$label-launcher").payload
    Check ($icon.visible -and $icon.mouse_enabled -and $icon.rect.width -gt 0 -and $icon.rect.height -gt 0) 'Missing visible minimap launcher'
    $point = @{ x=($icon.rect.x + $icon.rect.width/2); y=($icon.rect.y + $icon.rect.height/2) }
    $hover = @{ op='dispatch_input'; input=(@{kind='mouse_move'} + $point) }
    $click = @{ op='dispatch_input'; input=(@{kind='mouse_click';button='left'} + $point) }
    # Observe dispatch without replacing the addon's registered OnClick handler.
    $assets = @"
local button = LibDBIcon10_RurutiaSuite
button:HookScript('OnClick', function(_, key) VerifyEmulateClick = key end)
return RSOptionsPanel ~= nil and RurutiaSuite.OptionsPanel.registered == true
    and button.rsPortraitMask ~= nil and button.icon:GetMaskTexture(1) == button.rsPortraitMask
    and button.icon:GetTexture() == [[Interface\AddOns\RurutiaSuite\Media\icon]]
    and button.rsPortraitMask:GetTexture() == [[Interface\AddOns\RurutiaSuite\Media\LauncherCircleMask]]
"@
    $null = Invoke-CheckedApply $sid "$label-observe" @('--eval',$assets)
    $null = Invoke-CheckedApply $sid "$label-hover" @('--actions-json',(ConvertTo-Json -InputObject @($hover) -Compress -Depth 4),'--eval','A_Admin == nil')
    $status = (Invoke-Emu @('inspect','--session',$sid,'--kind','status') "$label-hover-status").payload
    Check ($status.hovered_frame -eq $icon.frame_id) 'Pointer did not hit LibDBIcon10_RurutiaSuite'
    $null = Invoke-CheckedApply $sid "$label-click" @('--actions-json',(ConvertTo-Json -InputObject @($click) -Compress -Depth 4),'--eval',"VerifyEmulateClick == 'LeftButton'")
    $world = (Invoke-Emu @('inspect','--session',$sid,'--kind','state') "$label-state").payload
    Check ($null -ne $world.units.player -and !$world.api_stubs.PSObject.Properties.Name) 'Persistent run installed StubApi rules'
    $frame = (Invoke-Emu @('inspect','--session',$sid,'--kind','frame','--target','RurutiaSuiteMainWindow') "$label-after-click").payload
    if (!$frame.shown) { $null = Invoke-CheckedApply $sid "$label-reopen" @('--slash','/rs','--eval',$verifiedRS) }
}
function Invoke-SessionDrive($label, $addon, [switch]$Headed) {
    $isRS = $addon -eq $rurutia
    $sid = 'verify-' + [guid]::NewGuid().ToString('N')
    Add-Content -LiteralPath $sessions -Value $sid
    $launch = @('start','--session',$sid,'--addon',$addon,'--channel','retail','--viewport','2560x1440','--ui-scale','1.0')
    if ($Headed) { $launch += '--headed' }
    $started = Invoke-Emu $launch "$label-start"
    try {
        Check ($started.headed -eq $Headed.IsPresent -and $started.status.boot_mode -eq 'full_game' -and !$started.status.lua_error_count) "$label did not reach full game readiness"
        if ($isRS) {
            $null = Invoke-CheckedApply $sid "$label-open" @('--slash','/rs','--eval',$verifiedRS)
            Test-RurutiaLauncher $sid $label
            $frameName = 'RurutiaSuiteMainWindow'
        } else {
            $inputArgs = @('--if-revision','0','--slash','/dev','--eval',"LycheeDevInternal.Workbench.ShowPage('events') and LycheeToolkitWindow:IsShown() and A_Admin == nil",'--actions-json','[{"op":"set_unit_health","unit":"player","current":73,"max":100},{"op":"step_frames","frames":12}]')
            $first = Invoke-CheckedApply $sid "$label-apply" $inputArgs
            if (!$Headed) {
                $replay = Invoke-Emu (@('apply','--session',$sid,'--request-id',"$label-apply") + $inputArgs) 'slice-replay'
                Check ($first.journal_revision -eq 1 -and ($first | ConvertTo-Json -Depth 6) -ceq ($replay | ConvertTo-Json -Depth 6)) 'Replay failed to return the original receipt'
                $null = Invoke-Emu @('apply','--session',$sid,'--request-id','stale','--if-revision','0','--eval','1+1') 'slice-stale-conflict' $hostHome 4
                $null = Invoke-Emu @('apply','--session',$sid,'--request-id',"$label-apply",'--eval','1+1') 'slice-payload-conflict' $hostHome 4
                $health = (Invoke-Emu @('inspect','--session',$sid,'--kind','admin','--probe',"UnitHealth('player')") 'slice-inspect-admin').payload
                Check ($health.result -ceq '73') 'Admin probe did not observe the changed health'
                $trace = (Invoke-Emu @('inspect','--session',$sid,'--kind','trace') 'slice-event-trace').payload
                Check (@($trace.events | Where-Object { $_.event -eq 'UNIT_HEALTH' -and $_.args[0] -eq 'player' }).Count -gt 0) 'Player health change did not dispatch UNIT_HEALTH'
            }
            $frameName = 'LycheeToolkitWindow'
        }
        if ($Headed) {
            $null = Invoke-CheckedApply $sid "$label-tick" @('--actions-json','[{"op":"step_frames","frames":65}]','--eval',"not C_AddOns.IsAddOnLoaded('Blizzard_PTRFeedback') and A_Admin == nil")
            $shown = (Invoke-Emu @('inspect','--session',$sid,'--kind','frame','--target',$frameName) "$label-before-escape").payload
            Check ($shown.name -eq $frameName -and $shown.visible) "$frameName must be open before capture and Escape"
            $null = Get-Capture $sid $label
            Send-CanvasEscape $started $label
            $deadline = [DateTime]::UtcNow.AddSeconds(8)
            do {
                $frame = (Invoke-Emu @('inspect','--session',$sid,'--kind','frame','--target',$frameName) "$label-escape").payload
                if ($null -ne $frame -and !$frame.shown) { break }
                Start-Sleep -Milliseconds 100
            } while ([DateTime]::UtcNow -lt $deadline)
            Check ($frame.name -eq $frameName -and !$frame.shown) "Native Escape did not close $frameName"
            $status = (Invoke-Emu @('inspect','--session',$sid,'--kind','status') "$label-final").payload
            $null = Invoke-CheckedApply $sid "$label-after-escape" @('--eval','A_Admin == nil')
            Check ($status.lua_error_count -eq 0) "Lua errors after native Escape in $label"
        } elseif ($isRS) {
            $ref = Get-Capture $sid 'rurutia-2560x1440'
            $candidate = Get-Capture $sid 'rurutia-candidate'
            Compare-Captures $ref $candidate 'rurutia-visual-diff'
        } else {
            $ref = Get-Capture $sid 'events-2560x1440-ref'
            $candidate = Get-Capture $sid 'events-2560x1440-cand'
            Compare-Captures $ref $candidate 'visual-diff-pass'
        }
    } finally {
        $stopped = Invoke-Emu @('stop','--session',$sid) "$label-stop"
        Check ($stopped.stopped -and $stopped.pid -eq $started.pid) "Host $sid did not acknowledge stop"
        $process = Get-Process -Id $started.pid -ErrorAction SilentlyContinue
        if ($process) { Check ($process.WaitForExit(10000)) "Host $sid remained alive after stop" }
    }
}

function Test-LoaderBoundaries {
    $folder = [IO.Directory]::CreateDirectory((Join-Path $work 'ReloadProbe')).FullName
    $toc = Join-Path $folder 'ReloadProbe.toc'
    $xml = Join-Path $folder 'Frames.xml'
    $lua = Join-Path $folder 'Main.lua'
    Set-Content -LiteralPath $toc -Value 'Frames.xml','Main.lua'
    Set-Content -LiteralPath $xml -Value '<Ui><Frame name="StableWidget"/></Ui>'
    Set-Content -LiteralPath $lua -Value 'return'
    $sid = 'verify-' + [guid]::NewGuid().ToString('N')
    Add-Content -LiteralPath $sessions -Value $sid
    $start = Invoke-Emu @('start','--session',$sid,'--addon',$toc) 'reload-start'
    try {
        Set-Content -LiteralPath $xml -Value '<Ui><Frame name="CandidateTemplate" virtual="true"/><Frame name="CandidateWidget"/></Ui>'
        Set-Content -LiteralPath $lua -Value 'error("candidate rejected after XML")'
        $null = Invoke-Emu @('apply','--session',$sid,'--request-id','broken','--reload') 'reload-rejected' $hostHome 5
        $errorMessage = (Get-Content -Raw -LiteralPath (Join-Path $proof 'reload-rejected.json') | ConvertFrom-Json).error.message
        Check ($errorMessage -like '*candidate rejected after XML*') 'Reload failed before candidate file execution'
        $old = Invoke-CheckedApply $sid 'reload-active' @('--eval',"StableWidget ~= nil and CandidateWidget == nil and C_XMLUtil.GetTemplateInfo('CandidateTemplate') == nil")
        Check ($old.receipt.generation -eq $start.status.generation) 'Rejected candidate changed generation'
        Set-Content -LiteralPath $lua -Value 'return'
        $new = Invoke-CheckedApply $sid 'reload-committed' @('--reload','--eval',"StableWidget == nil and CandidateWidget ~= nil and C_XMLUtil.GetTemplateInfo('CandidateTemplate') ~= nil")
        Check ($new.receipt.generation -eq $start.status.generation + 1) 'Repaired candidate did not advance generation'
    } finally {
        $stop = Invoke-Emu @('stop','--session',$sid) 'reload-stop'
        Check ($stop.stopped -and $stop.pid -eq $start.pid) 'Reload probe failed to stop'
    }
    $lod = [IO.Directory]::CreateDirectory((Join-Path $work 'BrokenLod')).FullName
    $manifest = Join-Path $lod 'BrokenLod.toc'
    Set-Content -LiteralPath $manifest -Value '## LoadOnDemand: 1','Main.lua'
    Set-Content -LiteralPath (Join-Path $lod 'Main.lua') -Value "assert(C_AddOns.LoadAddOn('BrokenLod')); error('failed after reentry')"
    $eval = "local ok,reason=C_AddOns.LoadAddOn('BrokenLod'); return not ok and reason:find('failed after reentry') ~= nil and not C_AddOns.IsAddOnLoaded('BrokenLod')"
    $result = Invoke-Emu @('run','--addon',$manifest,'--eval',$eval) 'lod-failure'
    Check ($result.eval_result -ceq 'true' -and $result.lua_errors -like '*failed after reentry*') 'Failed reentrant load was published or never reached the nested call'
    Set-Content -LiteralPath $toc -Value '## LoadOnDemand: 1','Main.lua'
    Set-Content -LiteralPath $lua -Value "assert(C_AddOns.LoadAddOn('ReloadProbe'))"
    Set-Content -LiteralPath $manifest -Value '## LoadOnDemand: 1','## LoadWith: ReloadProbe','Main.lua'
    $eval = "return C_AddOns.LoadAddOn('ReloadProbe') and select(2,C_AddOns.IsAddOnLoaded('ReloadProbe')) and not C_AddOns.IsAddOnLoaded('BrokenLod')"
    $result = Invoke-Emu @('run','--addon',$toc,'--addon',$manifest,'--eval',$eval) 'lod-follower'
    Check ($result.eval_result -ceq 'true' -and $result.lua_errors -like '*BrokenLod LoadWith ReloadProbe*failed after reentry*') 'A follower failure changed the parent receipt or lost the diagnostic'
}
