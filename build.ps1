# コトコメを組み立てて、インストーラを dist\ に作る。
#   powershell -ExecutionPolicy Bypass -File build.ps1
#   powershell -ExecutionPolicy Bypass -File build.ps1 -Update   ← 入れてある OBS の中身だけを置き換える（OBS は開いたままでよい）
# ネットは使わない（部品は手元の cargo の控えから）。声のデータは data\voices・data\yomi に置いておく。
param([string]$TargetDir = "", [switch]$Update)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
if (-not $TargetDir) { $TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $PSScriptRoot 'target' } }
$env:CARGO_TARGET_DIR = $TargetDir

foreach ($need in 'data\voices\gh_v1\model.safetensors', 'data\yomi\model.safetensors', 'data\yomi\words.tsv') {
    if (-not (Test-Path $need)) { throw "声のデータがありません: $need（配布版のインストーラで入る data\voices と data\yomi を data\ に写す）" }
}
# 配る DLL に、組み立てた PC のフォルダ名が残らないようにする
$env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$env:USERPROFILE\.cargo\registry=cargo", "--remap-path-prefix=$PSScriptRoot=kotocome") -join [char]0x1f
cargo build --release --offline --workspace
if ($LASTEXITCODE) { throw "ビルドに失敗しました" }
$dll = Join-Path $TargetDir 'release\kotocome.dll'
$core = Join-Path $TargetDir 'release\kotocome_core.dll'
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
if ($Update) {
    # 入口（0.2.0 以降）が入っていれば、中身のファイルを置き換えるだけで、動いている OBS が読み込み直す
    $dest = Join-Path $env:ProgramData 'obs-studio\plugins\kotocome\data\core'
    if (-not (Test-Path $dest)) { throw "開いたまま更新できる入口がまだ入っていません。一度 OBS を閉じて、インストーラ（0.2.0 以降）を入れてください: $dest" }
    Copy-Item $core (Join-Path $dest 'kotocome_core.dll') -Force
    "中身を置き換えました（$version）。OBS が開いていれば、数秒で切り替わります。"
    return
}
$iscc = @("$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw "Inno Setup 6 が見つかりません" }
& $iscc "/DMyAppVersion=$version" "/DMyDll=$dll" "/DMyCore=$core" /Qp installer\kotocome.iss
if ($LASTEXITCODE) { throw "インストーラを作れませんでした" }
Get-Item "dist\Kotocome-OBS-Setup-$version.exe" | Select-Object Name, @{n='MB';e={[math]::Round($_.Length/1MB,1)}}
