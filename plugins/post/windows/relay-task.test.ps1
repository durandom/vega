# Exercise the launcher without creating tasks or touching a real relay.
$ErrorActionPreference = 'Stop'
$global:vegaRelayTaskTest = @{}
$launcher = Join-Path $PSScriptRoot 'relay-task.ps1'
function Assert($Condition, $Message) { if (-not $Condition) { throw $Message } }
function New-Object([string]$ComObject) {
    Assert ($ComObject -eq 'Schedule.Service') 'unexpected COM object'
    return $global:vegaRelayTaskTest.service
}
function Test-Path {
    param($LiteralPath)
    $global:vegaRelayTaskTest.polls++
    return ($global:vegaRelayTaskTest.ready -and $global:vegaRelayTaskTest.polls -gt 2)
}
function Start-Sleep { param($Milliseconds) } # Poll deterministically, without real sleeps.
$global:vegaRelayTaskTest.instance = [pscustomobject]@{}
$global:vegaRelayTaskTest.instance | Add-Member ScriptMethod Stop {
    $global:vegaRelayTaskTest.stopped = $true
    throw 'There is no running instance of the task. (0x8004130B)'
}
$global:vegaRelayTaskTest.entry = [pscustomobject]@{ State = 3; LastTaskResult = 1 }
$global:vegaRelayTaskTest.entry | Add-Member ScriptMethod Run { param($Params) return $global:vegaRelayTaskTest.instance }
$global:vegaRelayTaskTest.folder = [pscustomobject]@{}
$global:vegaRelayTaskTest.folder | Add-Member ScriptMethod RegisterTaskDefinition { return $global:vegaRelayTaskTest.entry }
$global:vegaRelayTaskTest.folder | Add-Member ScriptMethod DeleteTask { $global:vegaRelayTaskTest.deleted = $true }
$global:vegaRelayTaskTest.actions = [pscustomobject]@{}
$global:vegaRelayTaskTest.actions | Add-Member ScriptMethod Create { return [pscustomobject]@{ Path = ''; Arguments = '' } }
$global:vegaRelayTaskTest.task = [pscustomobject]@{
    Principal = [pscustomobject]@{ LogonType = 0; RunLevel = 0 }
    Settings = [pscustomobject]@{ ExecutionTimeLimit = ''; DisallowStartIfOnBatteries = $true; StopIfGoingOnBatteries = $true }
    Actions = $global:vegaRelayTaskTest.actions
}
$global:vegaRelayTaskTest.service = [pscustomobject]@{}
$global:vegaRelayTaskTest.service | Add-Member ScriptMethod Connect {}
$global:vegaRelayTaskTest.service | Add-Member ScriptMethod GetFolder { return $global:vegaRelayTaskTest.folder }
$global:vegaRelayTaskTest.service | Add-Member ScriptMethod NewTask { return $global:vegaRelayTaskTest.task }
foreach ($isReady in @($true, $false)) {
    $global:vegaRelayTaskTest.ready = $isReady
    $global:vegaRelayTaskTest.polls = 0
    $global:vegaRelayTaskTest.stopped = $false
    $global:vegaRelayTaskTest.deleted = $false
    $errorText = ''
    $timeout = if ($isReady) { 60 } else { 0 }
    try { & $launcher -Exe 'owned.exe' -Ready 'owned.ready' -Launch 'owned.json' -TaskName 'owned' -ReadyTimeoutSeconds $timeout }
    catch { $errorText = $_.Exception.Message }
    Assert $global:vegaRelayTaskTest.deleted 'task definition was not deleted'
    if ($global:vegaRelayTaskTest.ready) {
        Assert (-not $global:vegaRelayTaskTest.stopped) 'ready worker was stopped'
        Assert ($errorText -eq '') "ready worker failed: $errorText"
    } else {
        Assert $global:vegaRelayTaskTest.stopped 'timeout did not attempt to stop the worker'
        Assert ($errorText -match '^Worker readiness timed out') "cleanup masked timeout: $errorText"
        Assert ($errorText -match 'state=3, last result=1') "missing scheduler diagnostics: $errorText"
    }
}
Write-Output 'relay-task tests passed'
