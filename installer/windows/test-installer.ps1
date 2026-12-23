# Installe, met à jour puis désinstalle OpenCam sur un vrai Windows.
# Modifie la session Windows courante : prévu pour l'intégration continue.
param([Parameter(Mandatory)] [string] $SourceExe, [Parameter(Mandatory)] [string] $DecoderDir)
$ErrorActionPreference = 'Stop'

$iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
$out = Join-Path $env:RUNNER_TEMP 'opencam-setup'
$app = Join-Path $env:RUNNER_TEMP 'Été 2026\OpenCam'
$data = "$env:APPDATA\OpenCam"
$cam = "$env:LOCALAPPDATA\OpenCam"
$clsid = '{7A4B9C12-3E5F-4A8B-9C1D-2E3F4A5B6C7D}'
$classes = 'HKCU:\Software\Classes\CLSID'
$instance = "$classes\{860BB310-5D01-11d0-BD3B-00A0C911CE86}\Instance\$clsid"
$shortcut = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\OpenCam.lnk"
$silent = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'

function Check([string] $What, $Condition) {
    if (-not $Condition) { throw "ECHEC : $What" }
    Write-Host "ok : $What"
}
function Run([string] $Exe, [string[]] $Arguments) {
    (Start-Process $Exe $Arguments -Wait -PassThru).ExitCode
}
function Build([string] $Version) {
    & $iscc /Q "/DAppVersion=$Version" "/DSourceExe=$SourceExe" "/DDecoderDir=$DecoderDir" "/O$out\$Version" "$PSScriptRoot\opencam.iss"
    Check "installateur $Version compilé" ($LASTEXITCODE -eq 0)
    "$out\$Version\OpenCam-Setup.exe"
}

$first = Build '0.1'
$second = Build '0.2'

# Une ancienne version a laissé sa DLL, et un nom de caméra a été choisi.
New-Item -ItemType Directory -Force $data, $cam | Out-Null
Set-Content "$cam\opencam_vcam.dll" 'ancienne'
[IO.File]::WriteAllText("$data\settings.json", '{"vcam_name":"Salon été"}')

Check 'installation' ((Run $first ($silent + "/DIR=`"$app`"")) -eq 0)
Check 'programme installé' (Test-Path "$app\OpenCam.exe")
Check 'décodeur vidéo installé' ((Run "$app\opencam-ffmpeg.exe" '-version') -eq 0)
Check 'raccourci du menu Démarrer' (Test-Path $shortcut)
Check 'nom de caméra choisi' ((Get-ItemProperty $instance).FriendlyName -eq 'Salon été')
$dll = (Get-ItemProperty "$classes\$clsid\InprocServer32").'(default)'
Check 'DLL enregistrée et présente' (Test-Path $dll)
Check 'ancienne DLL retirée' (-not (Test-Path "$cam\opencam_vcam.dll"))

cargo test -p vcam-sink --test windows_camera -- --ignored
Check 'caméra vue par DirectShow' ($LASTEXITCODE -eq 0)

Check 'mise à jour' ((Run $second $silent) -eq 0)
$uninstall = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{C1F0B7E4-52C9-4B0E-9E55-6B0C3E0E8A41}_is1'
Check 'version à jour, même dossier' ((Get-ItemProperty $uninstall).DisplayVersion -eq '0.2' -and
    (Get-ItemProperty $uninstall).InstallLocation.TrimEnd('\') -eq $app)

$running = [Threading.Mutex]::new($false, 'OpenCamStudio')
Check 'refus si OpenCam est ouvert' ((Run $second $silent) -ne 0)
$running.Dispose()

Check 'désinstallation' ((Run "$app\unins000.exe" $silent) -eq 0)
Check 'caméra retirée' (-not (Test-Path $instance) -and -not (Test-Path "$classes\$clsid") -and -not (Test-Path $dll))
Check 'programme et raccourci retirés' (-not (Test-Path "$app\OpenCam.exe") -and -not (Test-Path $shortcut))
Check 'réglages conservés' (Test-Path "$data\settings.json")
