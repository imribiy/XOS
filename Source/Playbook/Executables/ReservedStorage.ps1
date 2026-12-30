param([ValidateSet('Apply', 'Boot')][string]$Mode = 'Apply')

$script:ScriptLog = Join-Path $env:ProgramData 'AME\Logs\XOS-Scripts.log'
$script:ReserveKey = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\ReserveManager'
$script:InUseCode = -2146498187

function Write-ScriptLog([string]$Message) {
    try {
        if (!(Test-Path (Split-Path $script:ScriptLog -Parent))) {
            New-Item -Path (Split-Path $script:ScriptLog -Parent) -ItemType Directory -Force | Out-Null
        }
        ('[' + (Get-Date -Format 'yyyy-MM-dd HH:mm:ss') + '] ReservedStorage ' + $Mode + ': ' + $Message) |
            Out-File -FilePath $script:ScriptLog -Append -Encoding utf8
    } catch { }
}

function Get-ReservedStorageState {
    try { [string](Get-WindowsReservedStorageState -ErrorAction Stop).ReservedStorageState } catch { 'unknown' }
}

function Test-ServicingPending {
    if (Test-Path -LiteralPath (Join-Path $env:SystemRoot 'WinSxS\pending.xml')) { return $true }
    foreach ($k in @(
        'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending',
        'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootInProgress',
        'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\PackagesPending',
        'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired'
    )) {
        if (Test-Path -LiteralPath $k) { return $true }
    }
    return $false
}

function Get-ActiveScenario {
    try {
        $p = Get-ItemProperty -LiteralPath $script:ReserveKey -Name 'ActiveScenario' -ErrorAction Stop
        return [int]$p.ActiveScenario
    } catch {
        return 0
    }
}

function Invoke-DisableDism {
    $out = & dism.exe /Online /Set-ReservedStorageState /State:Disabled /NoRestart 2>&1
    $code = $LASTEXITCODE
    $state = Get-ReservedStorageState
    Write-ScriptLog ('DISM exit ' + $code + ', state ' + $state)
    $ok = ($state -eq 'Disabled' -or ($state -eq 'unknown' -and $code -eq 0))
    return [pscustomobject]@{ Ok = $ok; Code = $code; State = $state }
}

function Try-DisableReservedStorage([bool]$AllowClearStale) {
    $r = Invoke-DisableDism
    if ($r.Ok) { return [pscustomobject]@{ Ok = $true; PersistentInUse = $false } }
    if ($r.Code -ne $script:InUseCode) {
        return [pscustomobject]@{ Ok = $false; PersistentInUse = $false }
    }
    $active = Get-ActiveScenario
    if (Test-ServicingPending) {
        Write-ScriptLog ('ActiveScenario=' + $active + ', servicing pending; deferring')
        return [pscustomobject]@{ Ok = $false; PersistentInUse = $false }
    }
    if (-not $AllowClearStale) {
        return [pscustomobject]@{ Ok = $false; PersistentInUse = $false }
    }
    if ($active -eq 0) {
        Write-ScriptLog 'in use (0x800F0975) with ActiveScenario=0 and no pending servicing'
        return [pscustomobject]@{ Ok = $false; PersistentInUse = $true }
    }
    try {
        Set-ItemProperty -LiteralPath $script:ReserveKey -Name 'ActiveScenario' -Value 0 -Type DWord -ErrorAction Stop
        Write-ScriptLog ('cleared stale ActiveScenario=' + $active + ' (no pending servicing); retrying DISM')
    } catch {
        Write-ScriptLog ('failed to clear stale ActiveScenario=' + $active + ': ' + $_.Exception.Message)
        return [pscustomobject]@{ Ok = $false; PersistentInUse = $true }
    }
    $r2 = Invoke-DisableDism
    if ($r2.Ok) {
        return [pscustomobject]@{ Ok = $true; PersistentInUse = $false }
    }
    try {
        Set-ItemProperty -LiteralPath $script:ReserveKey -Name 'ActiveScenario' -Value $active -Type DWord -ErrorAction Stop
        Write-ScriptLog ('restored ActiveScenario=' + $active + ' after retry failed (exit ' + $r2.Code + ')')
    } catch {
        Write-ScriptLog ('failed to restore ActiveScenario=' + $active + ': ' + $_.Exception.Message)
    }
    return [pscustomobject]@{ Ok = $false; PersistentInUse = ($r2.Code -eq $script:InUseCode) }
}

$taskName = 'XOS-ReservedStorage'
$bootScript = Join-Path $env:SystemRoot 'XOS-RS.ps1'
$stateKey = 'HKLM:\SOFTWARE\XOSToolkit'
$triesValue = 'ReservedStorageBootTries'

function Remove-RetryArtifacts {
    & schtasks.exe /delete /tn $taskName /f 2>&1 | Out-Null
    Remove-ItemProperty -LiteralPath $stateKey -Name $triesValue -ErrorAction SilentlyContinue
    if ($Mode -eq 'Boot') {
        Remove-Item -LiteralPath $PSCommandPath -Force -ErrorAction SilentlyContinue
    } else {
        Remove-Item -LiteralPath $bootScript -Force -ErrorAction SilentlyContinue
    }
}

if ($Mode -eq 'Apply') {
    if ((Get-ReservedStorageState) -eq 'Disabled') {
        Write-ScriptLog 'already disabled'
        Remove-RetryArtifacts
        exit 0
    }
    $res = Try-DisableReservedStorage -AllowClearStale $false
    if ($res.Ok) {
        Write-ScriptLog 'disabled'
        Remove-RetryArtifacts
        exit 0
    }
    try {
        Copy-Item -LiteralPath $PSCommandPath -Destination $bootScript -Force -ErrorAction Stop
        if (!(Test-Path -LiteralPath $stateKey)) { New-Item -Path $stateKey -Force -ErrorAction Stop | Out-Null }
        Remove-ItemProperty -LiteralPath $stateKey -Name $triesValue -ErrorAction SilentlyContinue
        $tr = 'powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File ' + $bootScript + ' -Mode Boot'
        & schtasks.exe /create /ru SYSTEM /rl HIGHEST /sc ONSTART /tn $taskName /tr $tr /f 2>&1 | Out-Null
        $scCode = $LASTEXITCODE
        if ($scCode -ne 0) {
            Write-ScriptLog ('boot retry task creation failed, schtasks exit ' + $scCode)
            Remove-RetryArtifacts
            exit 1
        }
        Write-ScriptLog 'reserved storage busy; boot retry task created, schtasks exit 0'
    } catch {
        Write-ScriptLog ('boot retry setup failed: ' + $_.Exception.Message)
        Remove-RetryArtifacts
        exit 1
    }
    exit 0
}

if (!(Test-Path -LiteralPath $stateKey)) { New-Item -Path $stateKey -Force -ErrorAction SilentlyContinue | Out-Null }
$tries = 1 + [int](Get-ItemProperty -LiteralPath $stateKey -Name $triesValue -ErrorAction SilentlyContinue).$triesValue
Set-ItemProperty -LiteralPath $stateKey -Name $triesValue -Value $tries -Type DWord -ErrorAction SilentlyContinue
$done = $false
$giveUp = $false
for ($i = 0; $i -lt 5; $i++) {
    if (!(Test-Path -LiteralPath $PSCommandPath)) { exit 0 }
    if ((Get-ReservedStorageState) -eq 'Disabled') { $done = $true; break }
    $allowClear = ($i -ge 3)
    $res = Try-DisableReservedStorage -AllowClearStale $allowClear
    if ($res.Ok) { $done = $true; break }
    if ($res.PersistentInUse) { $giveUp = $true; break }
    if ($i -lt 4) { Start-Sleep -Seconds 60 }
}
if (!(Test-Path -LiteralPath $PSCommandPath)) { exit 0 }
if ($done -or $giveUp -or $tries -ge 3) {
    Write-ScriptLog ('finished after ' + $tries + ' boot(s), disabled=' + $done + ', giveUp=' + $giveUp)
    Remove-RetryArtifacts
} else {
    Set-ItemProperty -LiteralPath $stateKey -Name $triesValue -Value $tries -Type DWord -ErrorAction SilentlyContinue
}
exit 0
