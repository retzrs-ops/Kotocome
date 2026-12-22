; コトコメ（OBS プラグイン）のインストーラ
; 組み立ては build.ps1 を使う（ISCC でこのスクリプトを読む）

#define MyAppName "コトコメ（OBS プラグイン）"
#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif
#ifndef MyDll
  #define MyDll "..\target\release\kotocome.dll"
#endif
#ifndef MyCore
  #define MyCore "..\target\release\kotocome_core.dll"
#endif
#define MyAppPublisher "Retzn"
#define MyAppURL "https://retzrs-ops.github.io/kotocome/"
#define MyPluginDir "kotocome"

[Setup]
AppId={{6C0B5F0E-5A0D-4E4B-9B1D-7B1E3D2C9A41}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppVerName={#MyAppName} {#MyAppVersion}
UninstallDisplayName={#MyAppName}
; 管理者権限は使わない。C:\ProgramData は Users がフォルダを作れる
PrivilegesRequired=lowest
DefaultDirName={commonappdata}\obs-studio\plugins\{#MyPluginDir}
DisableDirPage=yes
DisableProgramGroupPage=yes
Uninstallable=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=Kotocome-OBS-Setup-{#MyAppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "japanese"; MessagesFile: "compiler:Languages\Japanese.isl"

[Messages]
japanese.FinishedLabel=コトコメ（OBS プラグイン）を入れました。%nOBS を開き直すと、ソースの＋から『コトコメ：コメント表示』『コトコメ：コメントした人の一覧』『コトコメ：読み上げ』を足せます。

[Files]
; 入口（OBS は {commonappdata}\obs-studio\plugins\<名前>\bin\64bit\ を読む）
Source: "{#MyDll}"; DestDir: "{app}\bin\64bit"; Flags: ignoreversion
; 中身。入口がこれを見張っていて、置き換わると OBS を開いたまま読み込み直す
Source: "{#MyCore}"; DestDir: "{app}\data\core"; Flags: ignoreversion
; 声のデータ（chibi-tts）
Source: "..\data\*"; DestDir: "{app}\data"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\THIRD_PARTY_LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Code]
// obs64.exe が動いていれば True
function IsObsRunning(): Boolean;
var
  ResultCode: Integer;
begin
  Result := False;
  if Exec(ExpandConstant('{cmd}'), '/C tasklist /FI "IMAGENAME eq obs64.exe" /NH | find /I "obs64.exe" >nul', '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
    Result := (ResultCode = 0);
end;

// 入れる前に OBS が閉じているか確かめる。静かな入れ方（/VERYSILENT）の時は出さずに進む
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if WizardSilent() then
    Exit;
  while IsObsRunning() do
  begin
    if MsgBox('OBS が起動しています。OBS を閉じてから続けてください。' + #13#10 +
              'OBS を閉じたら「再試行」を押してください。', mbError, MB_RETRYCANCEL) = IDCANCEL then
    begin
      Result := 'OBS を閉じてから、もう一度インストールしてください。';
      Exit;
    end;
  end;
end;
