# Windows only. Pair is a local, explicit operator action. No credential in argv.
param(
    [Parameter(Mandatory)][ValidateSet('Pair','Notify','Mcp')][string]$Mode,
    [Parameter(Mandatory)][string]$Mission,
    [Parameter(Mandatory)][string]$Conversation,
    [Parameter(Mandatory)][string]$Forge,
    [string]$Python
)
$ErrorActionPreference = 'Stop'
if ($Mission -cnotmatch '\A[0-9a-f]{32}\z' -or
    $Conversation -cnotmatch '\A[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}\z') {
    throw 'Expected a mission ID and an explicitly selected conversation UUID.'
}
$Forge = (Get-Item -LiteralPath $Forge -ErrorAction Stop).FullName
if ([IO.Path]::GetFileName($Forge) -ine 'forge.exe') { throw 'Expected forge.exe.' }
$folder = Join-Path $env:LOCALAPPDATA 'NextForge\Notifications'
$secretFile = Join-Path $folder "$Mission.$Conversation.dpapi"
$stateFile = Join-Path $folder "$Mission.sqlite"
if ($Mode -eq 'Pair') {
    [void][IO.Directory]::CreateDirectory($folder)
    if ((Test-Path -LiteralPath $stateFile) -or
        (Get-ChildItem -LiteralPath $folder -Filter "$Mission.*.dpapi" -File)) {
        throw 'Previous binding found. Stop both services and archive its state before rebinding.'
    }
    $secret = & $Forge mission bind $Mission
    if ($LASTEXITCODE -ne 0 -or $secret -isnot [string] -or $secret -cnotmatch '\A[0-9a-f]{64}\z') {
        throw 'Local Forge binding failed.'
    }
    $encrypted = ConvertFrom-SecureString (ConvertTo-SecureString $secret -AsPlainText -Force)
    [IO.File]::WriteAllText($secretFile, $encrypted, [Text.Encoding]::ASCII)
    Write-Output 'Paired for the current Windows account. Do not issue a second token.'
    return
}
$info = New-Object System.Diagnostics.ProcessStartInfo
$info.UseShellExecute = $false
if ($Mode -eq 'Notify') {
    if (-not $env:ANTIGRAVITY_LS_ADDRESS -or -not $Python) {throw 'Antigravity Sidecar environment and Python required.'}
    $info.FileName = (Get-Item -LiteralPath $Python).FullName
    $scriptPath = Join-Path $PSScriptRoot 'notify.py'
    $info.Arguments = '-I -B "{0}" --forge "{1}" --mission {2} --conversation {3} --parent {4}' -f $scriptPath,$Forge,$Mission,$Conversation,$PID
} else {
    $info.FileName = $Forge
    $info.Arguments = "mission-mcp $Mission"
}
$secure = ConvertTo-SecureString ([IO.File]::ReadAllText($secretFile))
$info.EnvironmentVariables['FORGE_MISSION_TOKEN'] = [System.Net.NetworkCredential]::new('', $secure).Password
$child = [System.Diagnostics.Process]::Start($info)
[void]$info.EnvironmentVariables.Remove('FORGE_MISSION_TOKEN')
$child.WaitForExit()
exit $child.ExitCode
