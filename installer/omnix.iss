; Setup di Omnix (Inno Setup 6). Si compila con installer\build.ps1, che passa la versione
; letta da Cargo.toml: ISCC /DAppVersion=x.y.z installer\omnix.iss

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{6F1C2B7E-4D3A-4E8B-9C51-0A7D2E9F3B64}
AppName=Omnix
AppVersion={#AppVersion}
AppVerName=Omnix {#AppVersion}
AppPublisher=teopost
AppPublisherURL=https://teopost.github.io/omnix/
AppSupportURL=https://github.com/teopost/omnix/issues
AppUpdatesURL=https://github.com/teopost/omnix/releases
DefaultDirName={autopf}\Omnix
DefaultGroupName=Omnix
DisableProgramGroupPage=yes
; Installazione per l'utente corrente senza diritti di amministratore; dal dialogo si può
; scegliere l'installazione per tutti gli utenti.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
SetupIconFile=..\assets\omnix.ico
UninstallDisplayIcon={app}\omnix.exe
UninstallDisplayName=Omnix
OutputDir=..\dist
OutputBaseFilename=Omnix-Setup-{#AppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; Omnix aperto: si chiude prima di sostituire l'eseguibile.
CloseApplications=yes
RestartApplications=no
; Registro sempre attivo (%TEMP%\Setup Log ...): utile se un aggiornamento non riesce.
SetupLogging=yes
VersionInfoVersion={#AppVersion}
VersionInfoProductName=Omnix

[Languages]
Name: "it"; MessagesFile: "compiler:Languages\Italian.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
it.AutoStart=Avvia Omnix con Windows (nell'area di notifica)
en.AutoStart=Start Omnix with Windows (in the notification area)
it.Options=Opzioni:
en.Options=Options:

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "autostart"; Description: "{cm:AutoStart}"; GroupDescription: "{cm:Options}"; Flags: unchecked

[Files]
Source: "..\target\release\omnix.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist

[Icons]
Name: "{autoprograms}\Omnix"; Filename: "{app}\omnix.exe"
Name: "{autodesktop}\Omnix"; Filename: "{app}\omnix.exe"; Tasks: desktopicon

[Registry]
; Stesso valore che scrive Impostazioni › Avvia con Windows.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Omnix"; ValueData: """{app}\omnix.exe"" --tray"; Tasks: autostart; Flags: uninsdeletevalue

[Run]
Filename: "{app}\omnix.exe"; Description: "{cm:LaunchProgram,Omnix}"; Flags: nowait postinstall skipifsilent
; Aggiornamento avviato da Omnix (setup silenzioso con /relaunch=1): Omnix si riapre da solo.
Filename: "{app}\omnix.exe"; Flags: nowait runasoriginaluser; Check: RelaunchAfterUpdate
; Setup già elevato da Omnix (/relaunch=2, per tutti gli utenti): si riapre tramite Esplora
; risorse, così Omnix non gira come amministratore.
Filename: "{win}\explorer.exe"; Parameters: """{app}\omnix.exe"""; Flags: nowait; Check: RelaunchViaExplorer

[UninstallRun]
; Disinstallazione: l'eventuale avvio automatico impostato dal programma va tolto.
Filename: "{sys}\reg.exe"; Parameters: "delete HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v Omnix /f"; Flags: runhidden; RunOnceId: "DelAutostart"

; I dati (connessioni, impostazioni, backup in %APPDATA%\Omnix) restano dopo la disinstallazione.

[Code]
function CreateFileW(Name: String; Access, Share, Security, Disposition, Flags, Template: LongInt): LongInt;
  external 'CreateFileW@kernel32.dll stdcall';
function CloseHandle(Handle: LongInt): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';

function RelaunchAfterUpdate: Boolean;
begin
  Result := ExpandConstant('{param:relaunch|0}') = '1';
end;

function RelaunchViaExplorer: Boolean;
begin
  Result := ExpandConstant('{param:relaunch|0}') = '2';
end;

{ L'eseguibile non si apre in scrittura finché un processo Omnix lo sta usando. }
function ExeInUse(const F: String): Boolean;
var
  H: LongInt;
begin
  Result := False;
  if not FileExists(F) then
    Exit;
  H := CreateFileW(F, $40000000, 0, 0, 3, 0, 0);
  if H = -1 then
    Result := True
  else
    CloseHandle(H);
end;

{ Aggiornamento avviato da Omnix: Omnix si sta chiudendo (sessioni RDP, salvataggio).
  Si aspetta fino a 30 secondi che rilasci l'eseguibile prima di sostituirlo; poi ci
  pensa la chiusura delle applicazioni del setup. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  F: String;
  I: Integer;
begin
  Result := '';
  if not (RelaunchAfterUpdate or RelaunchViaExplorer) then
    Exit;
  F := ExpandConstant('{app}\omnix.exe');
  I := 0;
  while ExeInUse(F) and (I < 60) do
  begin
    Sleep(500);
    I := I + 1;
  end;
  Log(Format('Attesa chiusura di Omnix: %d ms, ancora in uso: %d', [I * 500, Ord(ExeInUse(F))]));
end;
