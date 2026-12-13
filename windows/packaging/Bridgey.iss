; The Windows installer for Bridgey by Round Robin (Inno Setup 6.3 or later), one per architecture. build-windows.ps1
; compiles it from the published app folder:
;
;   ISCC /DSourceDir=<publish\x64> /DArch=x64 /DVersion=1.1.0-beta.2 /DNumericVersion=1.1.0 /DOutputDir=<dir>
;        /DOutputName=Bridgey-RR-1.1.0-beta.2-windows-x64-setup windows\packaging\Bridgey.iss
;
; It installs for this Windows user only (no administrator prompt) into %LOCALAPPDATA%\Programs, adds Bridgey to the
; Start menu and to Settings > Apps, and opens Bridgey when it finishes. The self-updater runs the same installer with
; /VERYSILENT /DIR=<the running copy's folder> /WAITPID=<its process id>: Setup waits for that Bridgey to close, puts
; the new files in place and opens Bridgey again. Uninstalling closes Bridgey and removes its sign-in item and browser
; registrations; the data folder (pairings, settings, received files) stays.
;
; /DUpdateMarker=<file> also installs that file, for the UI test's update only.

#ifndef SourceDir
  #error SourceDir is required
#endif
#ifndef Arch
  #error Arch is required (x64 or arm64)
#endif
#ifndef Version
  #error Version is required
#endif
#ifndef NumericVersion
  #error NumericVersion is required
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif
#ifndef OutputName
  #define OutputName "Bridgey-setup"
#endif
#define AppName "Bridgey by Round Robin"
#define HostName "in.roundrobin.bridgey"
#define RunKey "Software\Microsoft\Windows\CurrentVersion\Run"

[Setup]
; Never change the AppId: Windows matches installs and updates by it.
AppId={{6F0C2B7E-3D51-4C8A-9E27-B1D4A6F5C903}
AppName={#AppName}
AppVersion={#Version}
AppVerName={#AppName} {#Version}
AppPublisher=Round Robin
AppPublisherURL=https://roundrobin.in
AppSupportURL=https://github.com/round-robin-solutions/bridgey
VersionInfoVersion={#NumericVersion}.0
VersionInfoProductVersion={#NumericVersion}.0
VersionInfoProductTextVersion={#Version}
VersionInfoDescription={#AppName} Setup
DefaultDirName={autopf}\{#AppName}
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
MinVersion=10.0.19041
SetupIconFile={#SourceDir}\Assets\Bridgey.ico
UninstallDisplayIcon={app}\Bridgey.exe
UninstallDisplayName={#AppName}
OutputDir={#OutputDir}
OutputBaseFilename={#OutputName}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; A Bridgey still running (an install by hand over it) is closed first; [Run] opens it again.
CloseApplications=force
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\*"; Excludes: "*.pdb"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs
#ifdef UpdateMarker
Source: "{#UpdateMarker}"; DestDir: "{app}"; Flags: ignoreversion
#endif

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\Bridgey.exe"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\Bridgey.exe"; Tasks: desktopicon

[Run]
; Also runs after a silent update, which is how Bridgey opens again.
Filename: "{app}\Bridgey.exe"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall

[UninstallRun]
Filename: "{app}\Bridgey.exe"; Parameters: "--quit"; Flags: runhidden waituntilterminated; RunOnceId: "QuitBridgey"

[Registry]
; Nothing is written here: these entries only remove, on uninstall, what Bridgey itself registers.
Root: HKCU; Subkey: "{#RunKey}"; ValueType: none; ValueName: "{#AppName}"; Flags: uninsdeletevalue dontcreatekey
Root: HKCU; Subkey: "Software\Google\Chrome\NativeMessagingHosts\{#HostName}"; Flags: uninsdeletekey dontcreatekey
Root: HKCU; Subkey: "Software\Microsoft\Edge\NativeMessagingHosts\{#HostName}"; Flags: uninsdeletekey dontcreatekey
Root: HKCU; Subkey: "Software\Chromium\NativeMessagingHosts\{#HostName}"; Flags: uninsdeletekey dontcreatekey
Root: HKCU; Subkey: "Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\{#HostName}"; Flags: uninsdeletekey dontcreatekey
Root: HKCU; Subkey: "Software\Mozilla\NativeMessagingHosts\{#HostName}"; Flags: uninsdeletekey dontcreatekey

[Code]
const
  SYNCHRONIZE = $00100000;

function OpenProcess(DesiredAccess: Cardinal; InheritHandle: Boolean; ProcessId: Cardinal): Cardinal;
  external 'OpenProcess@kernel32.dll stdcall';
function WaitForSingleObject(Handle: Cardinal; Milliseconds: Cardinal): Cardinal;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHandle(Handle: Cardinal): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';

// An update: wait up to 30 s for the Bridgey that started it to close, so its files can be replaced.
function InitializeSetup(): Boolean;
var
  Pid: Integer;
  Handle: Cardinal;
begin
  Pid := StrToIntDef(ExpandConstant('{param:WAITPID|0}'), 0);
  if Pid > 0 then
  begin
    Handle := OpenProcess(SYNCHRONIZE, False, Pid);
    if Handle <> 0 then
    begin
      WaitForSingleObject(Handle, 30000);
      CloseHandle(Handle);
    end;
  end;
  Result := True;
end;
