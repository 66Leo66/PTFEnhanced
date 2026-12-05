; Inno Setup Script — Punktfunk Custom Windows 11 22H2+ Host Installer
; Bundles our customized `punktfunk-host.exe` + `punktfunk-capture-worker.exe` alongside the
; UNTOUCHED official signed `pf-vdisplay` UMDF2/IddCx driver (Secure Boot stays ON; no Test Mode).
;
; Usage:
;   iscc /DHostBinDir=target\release /DDriverDir=packaging\windows\prebuilt-vdisplay custom\packaging\host-installer.iss

#ifndef HostBinDir
  #define HostBinDir "..\..\target\release"
#endif
#ifndef DriverDir
  #define DriverDir "..\..\packaging\windows\prebuilt-vdisplay"
#endif
#ifndef AppVersion
  #define AppVersion "0.48.0-custom"
#endif

[Setup]
AppId={{8D6B2A14-9F1E-4C4D-9B42-3C72D881C6E1}
AppName=Punktfunk Custom Host
AppVersion={#AppVersion}
AppPublisher=PTFEnhanced
DefaultDirName={autopf}\PunktfunkHost
DefaultGroupName=Punktfunk Host
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
OutputDir=..\..\dist
OutputBaseFilename=punktfunk-custom-host-{#AppVersion}-x64-setup
Compression=lzma2/ultra64
SolidCompression=yes
MinVersion=10.0.22621
WizardStyle=modern

[Files]
Source: "{#HostBinDir}\punktfunk-host.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#HostBinDir}\punktfunk-capture-worker.exe"; DestDir: "{app}"; Flags: ignoreversion
; Official prebuilt/signed pf-vdisplay UMDF2 driver (byte-for-byte untouched from upstream).
Source: "{#DriverDir}\*"; DestDir: "{app}\driver"; Flags: ignoreversion recursesubdirs createallsubdirs skipifsourcedoesntexist

[Run]
; Install official signed UMDF2 virtual display driver when staged in DriverDir.
Filename: "{sys}\pnputil.exe"; Parameters: "/add-driver ""{app}\driver\pf-vdisplay.inf"" /install"; Flags: runhidden waituntilterminated; Check: FileExists(ExpandConstant('{app}\driver\pf-vdisplay.inf'))
; Register LocalSystem SCM host service + firewall rules (runs across UAC and lock screen).
Filename: "{app}\punktfunk-host.exe"; Parameters: "service install"; Flags: runhidden waituntilterminated
Filename: "{app}\punktfunk-host.exe"; Parameters: "service start"; Flags: runhidden waituntilterminated

[UninstallRun]
Filename: "{app}\punktfunk-host.exe"; Parameters: "service stop"; Flags: runhidden waituntilterminated
Filename: "{app}\punktfunk-host.exe"; Parameters: "service uninstall"; Flags: runhidden waituntilterminated
