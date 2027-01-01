#requires -Version 7.3
[CmdletBinding()]
param()
. "$PSScriptRoot/common.ps1"
Enter-TabaProject
try {
  & "$PSScriptRoot/backend.ps1"
  Assert-TabaBackend
  python -I scripts/notices.py
  if ($LASTEXITCODE) { throw "License generation failed" }
  $name=python -I scripts/distribution.py --stem windows
  if ($LASTEXITCODE -or !$name) { throw 'Missing Windows package name' }
  $dist=Join-Path $TabaRoot 'dist'
  $dest=Join-Path $dist $name
  $archive=Join-Path $dist "$name.zip"
  $token=[guid]::NewGuid().ToString('N')
  $temp=Join-Path $TabaRoot ".work\package-$token.zip"
  $inputs=[ordered]@{
    'taba.exe'='target/release/taba.exe'
    'taba_explorer.dll'='target/release/taba_explorer.dll'
    'README.md'='README.md'
    'docs/architecture.md'='docs/architecture.md'
    'docs/appearance.md'='docs/appearance.md'
    'docs/integration.md'='docs/integration.md'
    'docs/preview.md'='docs/preview.md'
    'docs/parity.md'='docs/parity.md'
    'docs/manual.md'='docs/manual.md'
    'docs/linux.md'='docs/linux.md'
    'docs/recovery.md'='docs/recovery.md'
    'docs/container-formats.md'='docs/container-formats.md'
    'docs/assets/keyboard-extract.png'='docs/assets/keyboard-extract.png'
    'docs/assets/phase3d/after-dark-en-150.png'='docs/assets/phase3d/after-dark-en-150.png'
    'docs/assets/phase3d/after-light-zh-100.png'='docs/assets/phase3d/after-light-zh-100.png'
    'docs/assets/phase3d/baseline-dark-en-150.png'='docs/assets/phase3d/baseline-dark-en-150.png'
    'docs/assets/phase3d/baseline-light-zh-100.png'='docs/assets/phase3d/baseline-light-zh-100.png'
  }
  foreach($part in 'README.md','action-open.xml','action-extract-here.xml','action-extract-named.xml','action-extract.xml','action-add.xml','action-quick-add.xml'){
    $inputs["packaging/windows/$part"]="packaging/windows/$part"
  }
  foreach($part in '7z.dll','7z2606-src.tar.xz','License.txt','COPYING.txt','unRarLicense.txt','README.md'){
    $inputs["engine/$part"]="engine/$part"
  }
  foreach($part in 'cargo-licenses.tsv','cargo-notices.txt','TAFFY.txt','FLUENT-ICONS.txt','option-ext-0.2.0.crate','README.md'){
    $inputs["third-party/$part"]="third-party/$part"
  }
  foreach($part in 'Apache-2.0.txt','BSD-2-Clause.txt','CC-BY-SA-4.0.txt','GCC-exception-3.1.txt','GPL-2.0-only.txt','GPL-3.0-or-later.txt','ISC.txt','LLVM-exception.txt','MIT.txt','NCSA.txt','OFL-1.1.txt','Unicode-3.0.txt','COPYRIGHT-library.html'){
    $inputs["third-party/rust/$part"]="third-party/rust/$part"
  }
  foreach($item in $inputs.GetEnumerator()){
    if (!(Test-Path -LiteralPath $item.Value -PathType Leaf)){throw "缺少构建产物 $($item.Value)"}
  }
  if ((Get-FileHash 'target/release/engine/7z.dll').Hash -ne (Get-FileHash 'engine/7z.dll').Hash){throw '编译目录中的 7-Zip 已变化'}
  if ((Get-Item target/release/taba.exe).VersionInfo.ProductName -ne 'Taba'){throw '桌面资源信息丢失'}
  $cliHelp=& .\target\release\taba.exe --help
  if ($LASTEXITCODE -or !(($cliHelp -join " ") -match '\btui\b')){throw '完整包缺少全屏终端入口'}
  python -I scripts/feature_gate.py target/release/taba.exe --variant full
  if ($LASTEXITCODE){throw '打包程序缺少桌面界面'}
  $audit=python scripts/pe_audit.py target/release --variant full
  if ($LASTEXITCODE){throw 'PE 依赖检查未通过'}
  $audit|Set-Content -LiteralPath evidence/pe-imports.json -Encoding utf8NoBOM
  $zip=[IO.Compression.ZipFile]::Open($temp,[IO.Compression.ZipArchiveMode]::Create)
  try {
    foreach ($record in $inputs.GetEnumerator()){
      $entry=$zip.CreateEntry($record.Key,[IO.Compression.CompressionLevel]::SmallestSize)
      $entry.LastWriteTime=[DateTimeOffset]::new(2026,1,1,0,0,0,[TimeSpan]::Zero)
      $source=[IO.File]::OpenRead((Resolve-Path -LiteralPath $record.Value).Path)
      try {
        $stream=$entry.Open()
        try {$source.CopyTo($stream)} finally {$stream.Dispose()}
      } finally {$source.Dispose()}
    }
  } finally {$zip.Dispose()}
  # A fresh allowlisted ZIP never includes runtime settings or old test output.
  foreach($entry in $inputs.Keys){
    $target=Join-Path $dest $entry
    $parent=Split-Path -Parent $target
    for($p=$target; $p -ne $dist; $p=Split-Path -Parent $p){
      if (!$p.StartsWith($dist+'\',[StringComparison]::OrdinalIgnoreCase)){throw "越界 $target"}
      if ((Test-Path -LiteralPath $p) -and ((Get-Item -LiteralPath $p -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)){throw "拒绝跟随链接 $p"}
    }
    [void][IO.Directory]::CreateDirectory($parent)
    Copy-Item -LiteralPath $inputs[$entry] -Destination $target -Force
  }
  foreach($p in $archive,"$archive.sha256"){
    if ((Test-Path -LiteralPath $p) -and ((Get-Item -LiteralPath $p -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)){throw "拒绝跟随链接 $p"}
  }
  [IO.File]::Move($temp,$archive,$true)
  $sha=(Get-FileHash -LiteralPath $archive).Hash.ToLowerInvariant()
  [IO.File]::WriteAllText("$archive.sha256","$sha  $name.zip"+[Environment]::NewLine,[Text.Encoding]::ASCII)
  Write-Output "$archive $((Get-Item -LiteralPath $archive).Length) B"
  Write-Output "SHA-256 $sha"
} finally {Exit-TabaProject}
