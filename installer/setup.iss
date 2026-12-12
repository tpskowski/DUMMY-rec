[Setup]
AppName=DUMMY:rec
AppVersion={#AppVersion}
VersionInfoVersion={#AppVersion}.0
AppPublisher=tpskowski
AppPublisherURL=https://github.com/tpskowski/DUMMY-rec
AppUpdatesURL=https://github.com/tpskowski/DUMMY-rec/releases
PrivilegesRequired=lowest
#ifdef SmokeTest
; Isolate previous task choices and wizard data for each smoke run.
AppId=DUMMY-rec-Smoke-{#SmokeTest}
PrivilegesRequiredOverridesAllowed=commandline
#else
AppId=DUMMY-rec
PrivilegesRequiredOverridesAllowed=dialog
ChangesEnvironment=yes
#endif
DefaultDirName={autopf}\DUMMY-rec
DisableDirPage=no
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\assets\dummy-rec.ico
UninstallDisplayIcon={app}\DUMMY-rec.exe
OutputBaseFilename=DUMMY-rec-Setup
WizardStyle=modern
CloseApplications=no
RestartApplications=no
AllowUNCPath=no
AllowRootDirectory=no

[Tasks]
Name: "startmenu"; Description: "Create a &Start menu shortcut"
Name: "desktopicon"; Description: "Create a &desktop shortcut"; Flags: unchecked
Name: "addpath"; Description: "Add DUMMY-rec to &PATH to launch the app from a terminal"; Flags: unchecked

[Files]
Source: "..\dist\DUMMY-rec.exe"; DestDir: "{app}"; Flags: replacesameversion
Source: "installed.txt"; DestDir: "{app}"; DestName: "DUMMY-rec.install"; Flags: ignoreversion; AfterInstall: SaveRecordingDefault
Source: "installed.txt"; DestDir: "{app}"; DestName: "DUMMY-rec.scope"; Flags: ignoreversion; AfterInstall: SaveScope
Source: "..\LICENSE"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\THIRD-PARTY-NOTICES.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\dist\COPYRIGHT-library.html"; DestDir: "{app}\licenses"; Flags: ignoreversion

[Icons]
#ifdef SmokeTest
Name: "{app}\Start\DUMMY-rec"; Filename: "{app}\DUMMY-rec.exe"; Tasks: startmenu
Name: "{app}\Desktop\DUMMY-rec"; Filename: "{app}\DUMMY-rec.exe"; Tasks: desktopicon
#else
Name: "{autoprograms}\DUMMY-rec"; Filename: "{app}\DUMMY-rec.exe"; Tasks: startmenu
Name: "{autodesktop}\DUMMY-rec"; Filename: "{app}\DUMMY-rec.exe"; Tasks: desktopicon
#endif

[Run]
Filename: "{app}\DUMMY-rec.exe"; Parameters: "{code:LaunchArgs}"; Description: "Launch DUMMY:rec"; Flags: postinstall nowait skipifsilent
#ifndef SmokeTest
Filename: "{app}\DUMMY-rec.exe"; Parameters: "{code:LaunchArgs}"; Flags: nowait runasoriginaluser; Check: IsAppUpdate
#endif

[Code]
var
  RecordingPage: TInputQueryWizardPage;
  DefaultFolder, UpdateStage: String;
  Upgrading, HandoffAccepted: Boolean;
  OriginalExe, OriginalHash: String;

function IsAppUpdate: Boolean;
begin
  Result := UpdateStage <> '';
end;

function LaunchArgs(Param: String): String;
begin
  Result := '';
  if IsAppUpdate then Result := '--upgraded ' + UpdateStage
  else if Upgrading then Result := '--upgraded';
end;

function InstallScope: String;
begin
  if IsAdminInstallMode then Result := 'machine' else Result := 'user';
end;

procedure SaveScope;
begin
  if not SaveStringToFile(ExpandConstant('{app}\DUMMY-rec.scope'), InstallScope, False) then
    RaiseException('Could not save the update scope.');
end;

function CustomRecordingFolder: String;
begin
  Result := Trim(RecordingPage.Values[0]);
  if CompareText(RemoveBackslashUnlessRoot(Result), DefaultFolder) = 0 then
    Result := '';
end;

procedure BrowseRecordings(Sender: TObject);
var
  Folder: String;
begin
  Folder := CustomRecordingFolder;
  if (Folder = '') and not IsAdminInstallMode then Folder := DefaultFolder;
  if BrowseForFolder('Choose a recording folder', Folder, True) then
    RecordingPage.Values[0] := Folder;
end;

procedure InitializeWizard;
var
  Browse: TNewButton;
  Help: String;
begin
  UpdateStage := ExpandConstant('{param:DUMMYUPDATE|}');
  if IsAdminInstallMode then
    DefaultFolder := '%LOCALAPPDATA%\DUMMY-rec\Recordings'
  else
    DefaultFolder := ExpandConstant('{localappdata}\DUMMY-rec\Recordings');
  Help := 'Existing settings are preserved. You can change this folder later in Output settings.';
  if IsAdminInstallMode then
    Help := Help + #13#10#13#10 + 'The default gives each user a separate folder. A custom folder is shared by all new profiles.';
  RecordingPage := CreateInputQueryPage(wpSelectTasks, 'Recording folder',
    'Where should DUMMY:rec save new recordings?', Help);
  RecordingPage.Add('&Default folder:', False);
  RecordingPage.Values[0] := GetPreviousData('Recordings', '');
#ifdef SmokeTest
  if not IsAppUpdate then RecordingPage.Values[0] := ExpandConstant('{param:RECORDINGS|}');
#endif
  if RecordingPage.Values[0] = '' then RecordingPage.Values[0] := DefaultFolder;
#ifdef SmokeTest
  Log('Prefilled folder: ' + RecordingPage.Values[0]);
#endif
  Browse := TNewButton.Create(RecordingPage);
  Browse.Parent := RecordingPage.Surface;
  Browse.Caption := '&Browse...';
  Browse.Width := WizardForm.NextButton.Width;
  Browse.Height := WizardForm.NextButton.Height;
  Browse.Left := RecordingPage.SurfaceWidth - Browse.Width;
  Browse.Top := RecordingPage.Edits[0].Top;
  Browse.OnClick := @BrowseRecordings;
  RecordingPage.Edits[0].Width := Browse.Left - ScaleX(8);
end;

procedure RegisterPreviousData(PreviousDataKey: Integer);
begin
  SetPreviousData(PreviousDataKey, 'Recordings', CustomRecordingFolder);
end;

procedure SaveRecordingDefault;
var
  Folder: String;
begin
  Folder := CustomRecordingFolder;
  if Folder <> '' then
    if not SaveStringToFile(ExpandConstant('{app}\DUMMY-rec.install'),
      Utf8Encode('Recordings=' + Folder), False) then
      RaiseException('Could not save the recording folder.');
end;

function CreateFile(Name: String; Access, Share: Cardinal; Security: NativeInt;
  Disposition, Attrs: Cardinal; Template: NativeInt): NativeInt;
  external 'CreateFileW@kernel32.dll stdcall';
function CloseHandle(Handle: NativeInt): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';

function OpenReadyEvent(Access: Cardinal; Inherit: Boolean; Name: String): NativeInt;
  external 'OpenEventW@kernel32.dll stdcall';
function SignalReadyEvent(Handle: NativeInt): Boolean;
  external 'SetEvent@kernel32.dll stdcall';

function WaitForAcceptance(Handle: NativeInt; Milliseconds: Cardinal): Cardinal;
  external 'WaitForSingleObject@kernel32.dll stdcall';

function ReadyToUpgrade(AppDir: String): Boolean;
var
  Scope: AnsiString;
  Event, Accepted: NativeInt;
  I: Integer;
begin
  Result := False;
  if not WizardSilent or (Length(UpdateStage) <> 46) or
    (Copy(UpdateStage, 1, 14) <> '.dummy-update-') then exit;
  for I := 15 to 46 do
    if Pos(Copy(UpdateStage, I, 1), '0123456789abcdef') = 0 then exit;
  if not LoadStringFromFile(AppDir + '\DUMMY-rec.scope', Scope) or
     (String(Scope) <> InstallScope) then exit;
  Event := OpenReadyEvent(2, False, 'Local\DUMMY-rec-ready-' + UpdateStage);
  if Event = 0 then exit;
  Accepted := OpenReadyEvent($00100000, False, 'Local\DUMMY-rec-ready-accept-' + UpdateStage);
  if Accepted <> 0 then begin
    if SignalReadyEvent(Event) then
      Result := WaitForAcceptance(Accepted, 15000) = 0;
    CloseHandle(Accepted);
  end;
  CloseHandle(Event);
end;

function ValidRecordingFolder(Folder: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  if Length(Folder) < 3 then exit;
  if (Copy(Folder, 2, 2) <> ':\') or
     (Pos(Uppercase(Copy(Folder, 1, 1)), 'ABCDEFGHIJKLMNOPQRSTUVWXYZ') = 0) then exit;
  // Pos('?', Folder) can mistake non-ANSI characters for question marks.
  for I := 4 to Length(Folder) do
    case Ord(Folder[I]) of
      0..31, 34, 42, 47, 58, 60, 62, 63, 124: exit;
    end;
  Result := not FileExists(Folder);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  AppDir, Exe, Folder, OldVersion: String;
  Handle: NativeInt;
  Retries: Integer;
begin
  Result := '';
  Folder := CustomRecordingFolder;
  if (Folder <> '') and not ValidRecordingFolder(Folder) then begin
    Result := 'Choose a full folder path such as D:\Audio, or leave it blank for the default.';
    exit;
  end;
  AppDir := ExpandConstant('{app}');
  if WizardIsTaskSelected('addpath') then begin
    if (Pos(';', AppDir) > 0) or (Pos('%', AppDir) > 0) then
      Result := 'Choose a folder without semicolons or percent signs, or deselect PATH.'
    else if IsAdminInstallMode and
      (Pos(Lowercase(ExpandConstant('{commonpf}\')), Lowercase(AppDir)) <> 1) then
      Result := 'For a system PATH entry, choose a folder under Program Files or deselect PATH.';
    if Result <> '' then exit;
  end;
  Exe := AppDir + '\DUMMY-rec.exe';
  if IsAppUpdate and not FileExists(Exe) then begin
    Result := 'The installed recorder could not be found.';
    exit;
  end;
  if FileExists(Exe) then begin
    if not FileExists(AppDir + '\DUMMY-rec.install') then begin
      Result := 'A portable copy already exists here. Choose a different folder.';
      exit;
    end;
    Upgrading := GetVersionNumbersString(Exe, OldVersion) and (OldVersion <> '{#AppVersion}.0');
    Retries := 0;
    if IsAppUpdate then begin
      OriginalExe := Exe;
      OriginalHash := GetSHA256OfFile(Exe);
      if not ReadyToUpgrade(AppDir) then begin
        Result := 'Cannot confirm the running recorder or installation scope.';
        exit;
      end;
      { Only the requesting app closes itself. Never terminate a recorder. }
      HandoffAccepted := True;
#ifdef SmokeTest
      Retries := 10;
#else
      Retries := 300;
#endif
    end;
    repeat
      Handle := CreateFile(Exe, $40000000, 7, 0, 3, 0, 0);
      if (Handle <> -1) or (Retries = 0) then break;
      Sleep(100);
      Retries := Retries - 1;
    until False;
    if Handle = -1 then
      Result := 'Cannot update this copy. Finish recording and exporting, close DUMMY:rec, then retry.'
    else
      CloseHandle(Handle);
  end;
end;

function SameDir(A, B: String): Boolean;
begin
  Result := CompareText(RemoveBackslashUnlessRoot(RemoveQuotes(Trim(A))),
    RemoveBackslashUnlessRoot(RemoveQuotes(Trim(B)))) = 0;
end;

// Remove just one complete directory entry and retain the other entries verbatim.
function WithoutEntry(var Value: String; Dir: String): Boolean;
var
  Start, I: Integer;
begin
  Result := False;
  Start := 1;
  for I := 1 to Length(Value) + 1 do begin
    if (I > Length(Value)) or (Value[I] = ';') then begin
      if SameDir(Copy(Value, Start, I - Start), Dir) then begin
        if Start > 1 then Delete(Value, Start - 1, I - Start + 1)
        else Delete(Value, 1, I);
        Result := True;
        exit;
      end;
      Start := I + 1;
    end;
  end;
end;

const
#ifdef SmokeTest
  OwnerKey = 'Software\DUMMY-rec-Test-{#SmokeTest}';
#else
  OwnerKey = 'Software\DUMMY-rec\Installer';
#endif

function RegGetValue(Root: NativeInt; SubKey, Name: String; Flags: Cardinal;
  var Kind: Cardinal; Data, Size: NativeInt): LongInt;
  external 'RegGetValueW@advapi32.dll stdcall';

function WritePath(Key, Value: String): Boolean;
var
  Root: NativeInt;
  Kind: Cardinal;
begin
  // Keep literal REG_SZ paths literal and expandable REG_EXPAND_SZ paths expandable.
  if IsAdminInstallMode then Root := -2147483646 else Root := -2147483647;
  if RegValueExists(HKA, Key, 'Path') then begin
    if RegGetValue(Root, Key, 'Path', $10000006, Kind, 0, 0) <> 0 then
      RaiseException('Cannot determine PATH value type');
    if Kind = 1 then begin
      Result := RegWriteStringValue(HKA, Key, 'Path', Value);
      exit;
    end;
  end;
  Result := RegWriteExpandStringValue(HKA, Key, 'Path', Value);
end;

procedure ConfigurePath(Add: Boolean);
var
  Key, Value, Old, Dir, Probe: String;
begin
#ifdef SmokeTest
  Key := OwnerKey;
#else
  if IsAdminInstallMode then Key := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else Key := 'Environment';
#endif
  Dir := ExpandConstant('{app}');
  if RegValueExists(HKA, Key, 'Path') and
     not RegQueryStringValue(HKA, Key, 'Path', Value) then
    RaiseException('Cannot read PATH');
  if RegQueryStringValue(HKA, OwnerKey, 'PathEntry', Old) then begin
    if Add and SameDir(Old, Dir) then begin
      Probe := Value;
      if WithoutEntry(Probe, Dir) then exit;
    end;
    if WithoutEntry(Value, Old) then begin
      if not WritePath(Key, Value) then
        RaiseException('Cannot remove previous PATH entry');
    end;
    RegDeleteValue(HKA, OwnerKey, 'PathEntry');
    RegDeleteKeyIfEmpty(HKA, OwnerKey);
#ifndef SmokeTest
    RegDeleteKeyIfEmpty(HKA, 'Software\DUMMY-rec');
#endif
  end;
  if not Add then exit;
  Probe := Value;
  if WithoutEntry(Probe, Dir) then exit;
  if Value <> '' then Value := Value + ';';
  if not RegWriteStringValue(HKA, OwnerKey, 'PathEntry', Dir) then
    RaiseException('Cannot save PATH ownership');
  if not WritePath(Key, Value + Dir) then begin
    RegDeleteValue(HKA, OwnerKey, 'PathEntry');
    RaiseException('Cannot add directory to PATH');
  end;
end;

procedure UpdatePath(Add: Boolean);
begin
  try
    ConfigurePath(Add);
  except
    SuppressibleMsgBox(GetExceptionMessage + '. Check PATH in Windows Environment Variables.',
      mbError, MB_OK, IDOK);
  end;
end;

procedure CurStepChanged(Step: TSetupStep);
begin
  if Step = ssPostInstall then UpdatePath(WizardIsTaskSelected('addpath'));
  if Step = ssDone then HandoffAccepted := False;
end;

{ Recover only a confirmed handoff that failed, and only the unchanged
  original image. Never start an unknown or partially replaced file. }
procedure DeinitializeSetup;
var
  ResultCode: Integer;
begin
  if not HandoffAccepted then exit;
  try
    if not FileExists(OriginalExe) or (GetSHA256OfFile(OriginalExe) <> OriginalHash) then exit;
#ifdef SmokeTest
    SaveStringToFile(ExpandConstant('{src}\recovery-requested.txt'), UpdateStage, False);
#else
    if not ExecAsOriginalUser(OriginalExe, '--setup-failed ' + UpdateStage,
        ExtractFileDir(OriginalExe), SW_SHOWNORMAL, ewNoWait, ResultCode) then
      Log('Could not reopen the previous recorder: ' + IntToStr(ResultCode));
#endif
  except
    Log('Could not verify the previous recorder: ' + GetExceptionMessage);
  end;
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
begin
  if Step = usUninstall then UpdatePath(False);
end;
