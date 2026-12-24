#define MySrcDir           "D:\Vendor\ZipMania"
#define MyAppExe           MySrcDir + "\ZipMania.exe"
#define MyShellSub         "\shell\x64"
#define MyShellDll         MySrcDir + MyShellSub + "\ZipManiaShell.dll"
#define MyAppName          "ZipMania"
#define MyAppAuthor        "Kilhonet"
#define MyAppPublisherURL  "https://kilho.net"
#define StartYearCopyright "2026"
#define CurrentYear        GetDateTimeString('yyyy','','')

#define MyAppVersion() \
   ParseVersion(MyAppExe, Local[0], Local[1], Local[2], Local[3]), \
   Str(Local[0]) + "." + Str(Local[1]) + "." + Str(Local[2]) + "." + Str(Local[3])

#define MyShellDllVersion() \
   ParseVersion(MyShellDll, Local[0], Local[1], Local[2], Local[3]), \
   Str(Local[0]) + "." + Str(Local[1]) + "." + Str(Local[2]) + "." + Str(Local[3])

[Files]
Source: "{#MyAppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#MySrcDir}\zm.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#MySrcDir}{#MyShellSub}\ZipManiaShell.msix"; DestDir: "{app}{#MyShellSub}"; Flags: ignoreversion
Source: "{#MyShellDll}"; DestDir: "{app}{#MyShellSub}"; Flags: ignoreversion; Check: ShouldInstallShellDll
; 첫 페이지에 그릴 앱 아이콘 - 설치되지 않고 마법사만 쓴다 (서명할 파일이 아니라 저장소에서)
Source: "icon\ZipMania.ico"; Flags: dontcopy

[Setup]
AppId={#MyAppName}
AppName={cm:MyAppName}
AppVersion={#MyAppVersion}
AppVerName={cm:MyAppName} {#MyAppVersion}

AppPublisher={#MyAppAuthor}
AppPublisherURL={#MyAppPublisherURL}
AppSupportURL={#MyAppPublisherURL}
AppUpdatesURL={#MyAppPublisherURL}
AppCopyright=Copyright (C) {#StartYearCopyright}-{#CurrentYear} {#MyAppAuthor}

VersionInfoDescription={#MyAppName} installer
VersionInfoVersion={#MyAppVersion}
VersionInfoCompany={#MyAppAuthor}
VersionInfoCopyright={#MyAppAuthor}
VersionInfoProductName={#MyAppName}

; Windows 다크 모드를 따라가고(dynamic), 가로줄 없이 배경 그림 한 장처럼
WizardStyle=modern dynamic hidebevels
; 배율별 그림 중 맞는 것을 고른다 (installer\make_back.py 가 만듦)
WizardBackImageFile=installer\back-100.png,installer\back-125.png,installer\back-150.png,installer\back-200.png
WizardBackImageFileDynamicDark=installer\back-dark-100.png,installer\back-dark-125.png,installer\back-dark-150.png,installer\back-dark-200.png
WizardImageFile=
WizardSmallImageFile=
; 첫 페이지는 아이콘, 이름, 바탕 화면 체크 ([Code] InitializeWizard), 「설치」 를 누르면 바로 설치
DisableWelcomePage=no

ShowLanguageDialog=no
UsePreviousLanguage=no

ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

UsedUserAreasWarning=no
DefaultDirName={localappdata}\{#MyAppName}
DefaultGroupName={cm:MyAppName}
OutputDir="Z:\Release"
OutputBaseFilename={#MyAppName}Setup
UninstallDisplayIcon={app}\{#MyAppName}.exe
UninstallDisplayName={cm:MyAppName}

PrivilegesRequired=admin
DisableStartupPrompt=true
DisableProgramGroupPage=true
Compression=lzma/ultra64
UsePreviousAppDir=true
DisableDirPage=true
UserInfoPage=false
ShowTasksTreeLines=false
AlwaysShowDirOnReadyPage=false
AlwaysShowGroupOnReadyPage=false
FlatComponentsList=true
DisableFinishedPage=True
InternalCompressLevel=ultra64
SolidCompression=true
UninstallFilesDir={app}
AllowCancelDuringInstall=false
CreateUninstallRegKey=true
UninstallLogMode=overwrite
UpdateUninstallLogAppName=false
RestartIfNeededByRun=true
WizardImageStretch=true
SetupLogging=false
AppendDefaultDirName=false
DisableReadyPage=True

[Languages]
Name: en; MessagesFile: "compiler:Default.isl"
Name: ko; MessagesFile: "compiler:Languages\Korean.isl"

[CustomMessages]
en.MyAppName=ZipMania
ko.MyAppName=집매니아
en.RegisteringShell=Registering Explorer integration...
ko.RegisteringShell=탐색기 통합을 등록하는 중...
en.RestartingExplorer=Explorer is using the shell extension. Restarting it briefly...
ko.RestartingExplorer=탐색기가 셸 확장을 사용 중입니다. 잠시 다시 시작합니다...
en.ArchiveType=%1 Archive
ko.ArchiveType=%1 압축 파일
en.AppDescription=Archive manager
ko.AppDescription=압축 프로그램

[Icons]
Name: {group}\{cm:MyAppName}; Filename: {app}\{#MyAppName}.exe
Name: {autodesktop}\{cm:MyAppName}; Filename: {app}\{#MyAppName}.exe; Check: WantDesktopIcon

[Registry]
; 우클릭 셸 확장의 HKLM 사본(CLSID + 핸들러 키), HKCU 는 앱이 /inst 로 쓴다(반디집과 같은 형태)
; 승격 탐색기(UAC 해제, 내장 Administrator)는 HKCU 등록을 읽지 않는다
; 앱이 통합을 끄면 DLL 이 ZipMania.toml 의 shell_integration 을 보고 메뉴를 거른다(비승격 앱은 이 키를 못 지운다)
; CLSID 는 app\src\shell_reg.rs 의 CLSID_MENU, 중괄호는 {{ 로 이스케이프
Root: "HKLM"; Subkey: "Software\Classes\CLSID\{{02BEA257-B0A9-4B99-9A99-F3F61885D771}"; ValueType: string; ValueName: ""; ValueData: "ZipMania Shell Menu"; Flags: uninsdeletekey
Root: "HKLM"; Subkey: "Software\Classes\CLSID\{{02BEA257-B0A9-4B99-9A99-F3F61885D771}\InprocServer32"; ValueType: string; ValueName: ""; ValueData: "{app}\shell\x64\ZipManiaShell.dll"
Root: "HKLM"; Subkey: "Software\Classes\CLSID\{{02BEA257-B0A9-4B99-9A99-F3F61885D771}\InprocServer32"; ValueType: string; ValueName: "ThreadingModel"; ValueData: "Apartment"

; 파일 연결의 HKLM 사본(반디집과 같은 형태), 확장자 키와 UserChoice 는 앱이 HKCU 에만 쓴다
; ProgID = HKCU 를 보지 않는 탐색기 대비, RegisteredApplications/Capabilities = Windows 기본 앱 목록, [기본 앱 선택] 창
; 확장자 = file_assoc.rs 의 DEFAULT_ASSOC_EXTS, 아이콘 번호 = build.rs 가 icon/ 이름순으로 매긴 값, 둘 다 file_assoc.rs 테스트가 대조
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.zip"; ValueType: string; ValueName: ""; ValueData: "{cm:ArchiveType,ZIP}"; Flags: uninsdeletekey
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.zip\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\ZipMania.exe,-40017"
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.zip\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\ZipMania.exe"" --launch ""%1"""
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.7z"; ValueType: string; ValueName: ""; ValueData: "{cm:ArchiveType,7Z}"; Flags: uninsdeletekey
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.7z\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\ZipMania.exe,-40001"
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.7z\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\ZipMania.exe"" --launch ""%1"""
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.rar"; ValueType: string; ValueName: ""; ValueData: "{cm:ArchiveType,RAR}"; Flags: uninsdeletekey
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.rar\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\ZipMania.exe,-40011"
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.rar\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\ZipMania.exe"" --launch ""%1"""
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.tar"; ValueType: string; ValueName: ""; ValueData: "{cm:ArchiveType,TAR}"; Flags: uninsdeletekey
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.tar\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\ZipMania.exe,-40012"
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.tar\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\ZipMania.exe"" --launch ""%1"""
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.gz"; ValueType: string; ValueName: ""; ValueData: "{cm:ArchiveType,GZ}"; Flags: uninsdeletekey
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.gz\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\ZipMania.exe,-40007"
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.gz\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\ZipMania.exe"" --launch ""%1"""
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.tgz"; ValueType: string; ValueName: ""; ValueData: "{cm:ArchiveType,TGZ}"; Flags: uninsdeletekey
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.tgz\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\ZipMania.exe,-40015"
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.tgz\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\ZipMania.exe"" --launch ""%1"""
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.bz2"; ValueType: string; ValueName: ""; ValueData: "{cm:ArchiveType,BZ2}"; Flags: uninsdeletekey
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.bz2\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\ZipMania.exe,-40004"
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.bz2\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\ZipMania.exe"" --launch ""%1"""
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.xz"; ValueType: string; ValueName: ""; ValueData: "{cm:ArchiveType,XZ}"; Flags: uninsdeletekey
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.xz\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\ZipMania.exe,-40016"
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.xz\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\ZipMania.exe"" --launch ""%1"""
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.egg"; ValueType: string; ValueName: ""; ValueData: "{cm:ArchiveType,EGG}"; Flags: uninsdeletekey
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.egg\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\ZipMania.exe,-40006"
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.egg\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\ZipMania.exe"" --launch ""%1"""
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.alz"; ValueType: string; ValueName: ""; ValueData: "{cm:ArchiveType,ALZ}"; Flags: uninsdeletekey
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.alz\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\ZipMania.exe,-40003"
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.alz\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\ZipMania.exe"" --launch ""%1"""
Root: "HKLM"; Subkey: "Software\Classes\Applications\ZipMania.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "{cm:MyAppName}"; Flags: uninsdeletekey
Root: "HKLM"; Subkey: "Software\Classes\Applications\ZipMania.exe\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\ZipMania.exe"" --launch ""%1"""
Root: "HKLM"; Subkey: "Software\Classes\Applications\ZipMania.exe\SupportedTypes"; ValueType: string; ValueName: ".zip"; ValueData: ""
Root: "HKLM"; Subkey: "Software\Classes\Applications\ZipMania.exe\SupportedTypes"; ValueType: string; ValueName: ".7z"; ValueData: ""
Root: "HKLM"; Subkey: "Software\Classes\Applications\ZipMania.exe\SupportedTypes"; ValueType: string; ValueName: ".rar"; ValueData: ""
Root: "HKLM"; Subkey: "Software\Classes\Applications\ZipMania.exe\SupportedTypes"; ValueType: string; ValueName: ".tar"; ValueData: ""
Root: "HKLM"; Subkey: "Software\Classes\Applications\ZipMania.exe\SupportedTypes"; ValueType: string; ValueName: ".gz"; ValueData: ""
Root: "HKLM"; Subkey: "Software\Classes\Applications\ZipMania.exe\SupportedTypes"; ValueType: string; ValueName: ".tgz"; ValueData: ""
Root: "HKLM"; Subkey: "Software\Classes\Applications\ZipMania.exe\SupportedTypes"; ValueType: string; ValueName: ".bz2"; ValueData: ""
Root: "HKLM"; Subkey: "Software\Classes\Applications\ZipMania.exe\SupportedTypes"; ValueType: string; ValueName: ".xz"; ValueData: ""
Root: "HKLM"; Subkey: "Software\Classes\Applications\ZipMania.exe\SupportedTypes"; ValueType: string; ValueName: ".egg"; ValueData: ""
Root: "HKLM"; Subkey: "Software\Classes\Applications\ZipMania.exe\SupportedTypes"; ValueType: string; ValueName: ".alz"; ValueData: ""
Root: "HKLM"; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "ZipMania"; ValueData: "Software\ZipMania\Capabilities"; Flags: uninsdeletevalue
Root: "HKLM"; Subkey: "Software\ZipMania"; Flags: uninsdeletekey
Root: "HKLM"; Subkey: "Software\ZipMania\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "{cm:MyAppName}"
Root: "HKLM"; Subkey: "Software\ZipMania\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "{cm:AppDescription}"
Root: "HKLM"; Subkey: "Software\ZipMania\Capabilities"; ValueType: string; ValueName: "ApplicationIcon"; ValueData: "{app}\ZipMania.exe,0"
Root: "HKLM"; Subkey: "Software\ZipMania\Capabilities\FileAssociations"; ValueType: string; ValueName: ".zip"; ValueData: "ZipMania.zip"
Root: "HKLM"; Subkey: "Software\ZipMania\Capabilities\FileAssociations"; ValueType: string; ValueName: ".7z"; ValueData: "ZipMania.7z"
Root: "HKLM"; Subkey: "Software\ZipMania\Capabilities\FileAssociations"; ValueType: string; ValueName: ".rar"; ValueData: "ZipMania.rar"
Root: "HKLM"; Subkey: "Software\ZipMania\Capabilities\FileAssociations"; ValueType: string; ValueName: ".tar"; ValueData: "ZipMania.tar"
Root: "HKLM"; Subkey: "Software\ZipMania\Capabilities\FileAssociations"; ValueType: string; ValueName: ".gz"; ValueData: "ZipMania.gz"
Root: "HKLM"; Subkey: "Software\ZipMania\Capabilities\FileAssociations"; ValueType: string; ValueName: ".tgz"; ValueData: "ZipMania.tgz"
Root: "HKLM"; Subkey: "Software\ZipMania\Capabilities\FileAssociations"; ValueType: string; ValueName: ".bz2"; ValueData: "ZipMania.bz2"
Root: "HKLM"; Subkey: "Software\ZipMania\Capabilities\FileAssociations"; ValueType: string; ValueName: ".xz"; ValueData: "ZipMania.xz"
Root: "HKLM"; Subkey: "Software\ZipMania\Capabilities\FileAssociations"; ValueType: string; ValueName: ".egg"; ValueData: "ZipMania.egg"
Root: "HKLM"; Subkey: "Software\ZipMania\Capabilities\FileAssociations"; ValueType: string; ValueName: ".alz"; ValueData: "ZipMania.alz"
; cbz 연결은 1.2.2 에서 뺌 - 1.2.1 이하가 써 둔 등록 정리
Root: "HKLM"; Subkey: "Software\Classes\ZipMania.cbz"; ValueType: none; Flags: deletekey
Root: "HKLM"; Subkey: "Software\Classes\Applications\ZipMania.exe\SupportedTypes"; ValueType: none; ValueName: ".cbz"; Flags: deletevalue
Root: "HKLM"; Subkey: "Software\ZipMania\Capabilities\FileAssociations"; ValueType: none; ValueName: ".cbz"; Flags: deletevalue
Root: "HKLM"; Subkey: "Software\Classes\*\ShellEx\ContextMenuHandlers\ZipMania"; ValueType: string; ValueName: ""; ValueData: "{{02BEA257-B0A9-4B99-9A99-F3F61885D771}"; Flags: uninsdeletekey
Root: "HKLM"; Subkey: "Software\Classes\Directory\ShellEx\ContextMenuHandlers\ZipMania"; ValueType: string; ValueName: ""; ValueData: "{{02BEA257-B0A9-4B99-9A99-F3F61885D771}"; Flags: uninsdeletekey

[Run]
Filename: "{app}\{#MyAppName}.exe"; Parameters: "/inst"; \
  StatusMsg: "{cm:RegisteringShell}"; Flags: runasoriginaluser runhidden waituntilterminated
Filename: "{app}\{#MyAppName}.exe"; Flags: nowait postinstall skipifsilent runasoriginaluser; \
  Description: "{cm:MyAppName}"

[InstallDelete]
; 오픈소스 고지는 환경설정 [정보] 페이지가 보여 준다 - 1.1.0 이하가 깔아 둔 파일 정리
Type: files; Name: "{app}\THIRD-PARTY-NOTICES.txt"
; 1.2.0 부터 자체 엔진(KPack) - 1.1.x 이하가 깔아 둔 7-Zip 엔진 정리
Type: files; Name: "{app}\7z.dll"

[UninstallDelete]
Name: "{app}"; Type: filesandordirs

[Code]
const
  SHELL_DLL       = 'ZipManiaShell.dll';
  SHELL_DLL_OLD   = 'ZipManiaShell.old.dll';

var
  DesktopCheck: TNewCheckBox;
  ExplorerStopped: Boolean;
  ShellDllNeeded: Boolean;
  ShellDllChecked: Boolean;

// First page: hide the default image and welcome text, show icon, app name, version and
// the desktop shortcut check (on by default, then as last chosen, also used as-is in silent installs)
procedure InitializeWizard;
var
  Page: TNewNotebookPage;
  Icon: TBitmapImage;
  Title, Version, Measure: TNewStaticText;
  Size: Integer;
begin
  Page := WizardForm.WelcomePage;
  WizardForm.WizardBitmapImage.Visible := False;
  WizardForm.WelcomeLabel1.Visible := False;
  WizardForm.WelcomeLabel2.Visible := False;

  Size := ScaleX(64);
  Icon := TBitmapImage.Create(WizardForm);
  Icon.Parent := Page;
  Icon.SetBounds(0, ScaleY(96), Size, Size);
  ExtractTemporaryFile('ZipMania.ico');
  // Empty size list = read at box size (a list shrinks it and sticks it to the left), center afterwards
  InitializeBitmapImageFromIcon(Icon, ExpandConstant('{tmp}\ZipMania.ico'), clNone, []);
  Icon.Left := (Page.ClientWidth - Icon.Width) div 2;

  Title := TNewStaticText.Create(WizardForm);
  Title.Parent := Page;
  Title.AutoSize := True;
  Title.Font.Size := 24;
  Title.Font.Style := [fsBold];
  Title.Caption := ExpandConstant('{cm:MyAppName}');
  Title.Left := (Page.ClientWidth - Title.Width) div 2;
  Title.Top := Icon.Top + Icon.Height + ScaleY(12);

  Version := TNewStaticText.Create(WizardForm);
  Version.Parent := Page;
  Version.AutoSize := True;
  Version.Caption := '{#MyAppVersion}';
  Version.Left := (Page.ClientWidth - Version.Width) div 2;
  Version.Top := Title.Top + Title.Height + ScaleY(4);

  // The check box does not know its text width: measure the same text with a label, then center
  Measure := TNewStaticText.Create(WizardForm);
  Measure.Parent := Page;
  Measure.AutoSize := True;
  Measure.Caption := CustomMessage('CreateDesktopIcon');
  DesktopCheck := TNewCheckBox.Create(WizardForm);
  DesktopCheck.Parent := Page;
  DesktopCheck.Caption := CustomMessage('CreateDesktopIcon');
  DesktopCheck.Width := Measure.Width + ScaleX(24);
  DesktopCheck.Height := ScaleY(17);
  DesktopCheck.Left := (Page.ClientWidth - DesktopCheck.Width) div 2;
  DesktopCheck.Top := Page.ClientHeight - DesktopCheck.Height - ScaleY(24);
  DesktopCheck.Checked := GetPreviousData('DesktopIcon', '1') = '1';
  Measure.Free;
end;

// The next page is the install itself, so the first page button says Install
procedure CurPageChanged(CurPageID: Integer);
begin
  if CurPageID = wpWelcome then
    WizardForm.NextButton.Caption := SetupMessage(msgButtonInstall);
end;

function WantDesktopIcon: Boolean;
begin
  Result := DesktopCheck.Checked;
end;

// Remember the desktop shortcut check for the next install or upgrade (removed on uninstall)
procedure RegisterPreviousData(PreviousDataKey: Integer);
var
  Value: String;
begin
  if DesktopCheck.Checked then
    Value := '1'
  else
    Value := '0';
  SetPreviousData(PreviousDataKey, 'DesktopIcon', Value);
end;

procedure TaskKill(FileName: String);
var
  ErrorCode: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/f /im "' + FileName + '"', '',
       SW_HIDE, ewWaitUntilTerminated, ErrorCode);
end;

function CanWriteFile(const FileName: String): Boolean;
begin
  Result := SaveStringToFile(FileName, '', True);
end;

// Ask running ZipMania processes to close (Exe + Switch waits up to 10s), then force-kill leftovers
// until the installed exe is writable (0.25s x 20)
procedure StopApp(const Exe, Switch: String);
var
  ErrorCode, Loop: Integer;
  Target: String;
begin
  if FileExists(Exe) then
    Exec(Exe, Switch, '', SW_HIDE, ewWaitUntilTerminated, ErrorCode);
  Target := ExpandConstant('{app}\{#MyAppName}.exe');
  for Loop := 0 to 19 do begin
    if (not FileExists(Target)) or CanWriteFile(Target) then
      exit;
    TaskKill('{#MyAppName}.exe');
    Sleep(250);
  end;
end;

function ShellDllPath: String;
begin
  Result := ExpandConstant('{app}{#MyShellSub}\') + SHELL_DLL;
end;

function InstalledShellDllVersion: String;
begin
  if not GetVersionNumbersString(ShellDllPath, Result) then
    Result := '';
end;

function ShouldInstallShellDll: Boolean;
begin
  if not ShellDllChecked then begin
    ShellDllNeeded := InstalledShellDllVersion <> '{#MyShellDllVersion}';
    ShellDllChecked := True;
  end;
  Result := ShellDllNeeded;
end;

function ReleaseShellDll: Boolean;
var
  Path: String;
  Loop: Integer;
begin
  Result := True;
  Path := ShellDllPath;
  if not FileExists(Path) then
    exit;
  if CanWriteFile(Path) then
    exit;

  TaskKill('explorer.exe');
  ExplorerStopped := True;

  for Loop := 0 to 19 do begin
    Sleep(250);
    if CanWriteFile(Path) then
      exit;
  end;

  Result := False;
end;

procedure RestartExplorer;
var
  ErrorCode: Integer;
begin
  if not ExplorerStopped then
    exit;
  ExplorerStopped := False;
  if FindWindowByClassName('Shell_TrayWnd') <> 0 then
    exit;
  Exec(ExpandConstant('{win}\explorer.exe'), '', '', SW_SHOWNORMAL, ewNoWait, ErrorCode);
end;

procedure PrepareShellDllSlot;
var
  OldPath: String;
begin
  OldPath := ExpandConstant('{app}\') + SHELL_DLL_OLD;
  DeleteFile(OldPath);

  if not ReleaseShellDll then
    RenameFile(ShellDllPath, OldPath);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';

  // New exe from {tmp}: the installed one may predate /close, /uninst would drop file associations
  ExtractTemporaryFile('{#MyAppName}.exe');
  StopApp(ExpandConstant('{tmp}\{#MyAppName}.exe'), '/close');

  // Leftover from an earlier install whose DLL was still locked: try on every install, not only DLL updates
  DeleteFile(ExpandConstant('{app}\') + SHELL_DLL_OLD);

  if ShouldInstallShellDll then begin
    WizardForm.StatusLabel.Caption := ExpandConstant('{cm:RestartingExplorer}');
    PrepareShellDllSlot;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    RestartExplorer;
end;

function InitializeUninstall: Boolean;
begin
  Result := True;

  // /uninst closes running instances first, then removes registrations
  StopApp(ExpandConstant('{app}\{#MyAppName}.exe'), '/uninst');
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    PrepareShellDllSlot;

  if CurUninstallStep = usPostUninstall then
    RestartExplorer;
end;
