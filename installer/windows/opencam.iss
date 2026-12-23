; Installateur Windows d'OpenCam (Inno Setup 6.7).
;   iscc /DAppVersion=26.13 /DSourceExe=C:\chemin\app-desktop.exe /DDecoderDir=C:\chemin\decodeur opencam.iss
; DecoderDir : dossier rempli par installer/ffmpeg/build.sh

#ifndef AppVersion
  #error AppVersion manquant
#endif
#ifndef SourceExe
  #error SourceExe manquant
#endif
#ifndef DecoderDir
  #error DecoderDir manquant
#endif

[Setup]
; Ne jamais changer AppId : c'est lui qui permet la mise à jour par-dessus.
AppId={{C1F0B7E4-52C9-4B0E-9E55-6B0C3E0E8A41}
AppName=OpenCam
AppVersion={#AppVersion}
AppVerName=OpenCam {#AppVersion}
AppPublisher=OpenCam
AppPublisherURL=https://github.com/Julien0ff/OpenCam
AppSupportURL=https://github.com/Julien0ff/OpenCam/issues
; Même nom que dans main.rs.
AppMutex=OpenCamStudio
PrivilegesRequired=lowest
DefaultDirName={autopf}\OpenCam
DisableProgramGroupPage=yes
DisableDirPage=auto
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
SetupIconFile=..\..\crates\app-desktop\assets\icon.ico
UninstallDisplayIcon={app}\OpenCam.exe
UninstallDisplayName=OpenCam
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
OutputBaseFilename=OpenCam-Setup

[Languages]
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
fr.CameraFailed=OpenCam est installé, mais la caméra virtuelle n'a pas pu être ajoutée.%n%nOuvrez OpenCam pour réessayer. Le détail est dans :%n%1
en.CameraFailed=OpenCam is installed, but the virtual camera could not be added.%n%nOpen OpenCam to try again. Details are in:%n%1
fr.CameraNotRemoved=La caméra virtuelle n'a pas pu être retirée. Elle peut rester visible dans vos logiciels.
en.CameraNotRemoved=The virtual camera could not be removed. It may still appear in your apps.
fr.DeleteSettings=Supprimer aussi vos réglages (nom de la caméra, zoom, cadrage) ?
en.DeleteSettings=Also delete your settings (camera name, zoom, framing)?

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "OpenCam.exe"; Flags: ignoreversion
Source: "{#DecoderDir}\opencam-ffmpeg.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#DecoderDir}\LICENSE-FFmpeg.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\..\crates\app-desktop\assets\yunet_LICENSE"; DestDir: "{app}"; DestName: "LICENSE-YuNet.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\OpenCam"; Filename: "{app}\OpenCam.exe"
Name: "{autodesktop}\OpenCam"; Filename: "{app}\OpenCam.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\OpenCam.exe"; Description: "{cm:LaunchProgram,OpenCam}"; Flags: nowait postinstall skipifsilent

[Code]
function RunCameraCommand(Option: String): Boolean;
var
  ExitCode: Integer;
begin
  Result := Exec(ExpandConstant('{app}\OpenCam.exe'), Option, '', SW_HIDE,
    ewWaitUntilTerminated, ExitCode) and (ExitCode = 0);
  if not Result then
    Log(Option + ' : echec, code ' + IntToStr(ExitCode));
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  LogPath: String;
begin
  if (CurStep = ssPostInstall) and not RunCameraCommand('--register-camera') then
  begin
    LogPath := ExpandConstant('{userappdata}\OpenCam\opencam.log');
    SuppressibleMsgBox(FmtMessage(CustomMessage('CameraFailed'), [LogPath]), mbError, MB_OK, IDOK);
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usUninstall) and not RunCameraCommand('--unregister-camera') then
    SuppressibleMsgBox(CustomMessage('CameraNotRemoved'), mbError, MB_OK, IDOK);
  if (CurUninstallStep = usPostUninstall)
    and (SuppressibleMsgBox(CustomMessage('DeleteSettings'), mbConfirmation,
      MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES) then
    DelTree(ExpandConstant('{userappdata}\OpenCam'), True, True, True);
end;
