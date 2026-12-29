#requires -Version 7.3
[CmdletBinding()]
param([switch]$SkipDesktopProbe)
. "$PSScriptRoot/common.ps1"
Enter-TabaProject
$prevCross=$env:TABA_CROSS_RUN
try {
  Assert-TabaBackend
  $env:TABA_CROSS_RUN=$null
  $prefix=python -I scripts/distribution.py --stem windows
  if ($LASTEXITCODE -or !$prefix) { throw 'Missing Windows package name' }
  $zip="dist/$prefix.zip"
  $hash=(Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
  if ((Get-Content -LiteralPath "$zip.sha256" -Raw).Trim() -cne "$hash  $prefix.zip") {throw '便携包 SHA-256 不符'}
  $id=[guid]::NewGuid().ToString('N').Substring(0,8)
  $root="qa/便携 验收 $id"
  $log='evidence/accept'
  [void](New-Item -ItemType Directory -Path $root)
  [void](New-Item -ItemType Directory -Path $log -Force)
  $portable="$root/完整 Taba"
  [IO.Compression.ZipFile]::ExtractToDirectory((Resolve-Path -LiteralPath $zip).Path,(Join-Path $TabaRoot $portable))
  foreach($p in 'taba.exe','engine/7z.dll'){
    if ((Get-FileHash -LiteralPath "$portable/$p").Hash -ne (Get-FileHash -LiteralPath "target/release/$p").Hash){throw "二进制不一致 $p"}
  }
  Invoke-TabaLogged "$log/pe.log" python @('scripts/pe_audit.py',$portable,'--variant','full')
  $exe="$portable/taba.exe"
  # 统一入口：桌面与命令行共用同一个可执行文件，桌面用 --gui 启动。
  $gui=$exe
  $standalone=[ordered]@{'terminal'="$root/仅终端"; 'cli-only'="$root/精简 CLI"}
  foreach($p in $standalone.GetEnumerator()){
    $source="target/$($p.Key)/release"
    $copy=$p.Value
    [void](New-Item -ItemType Directory -Path "$copy/engine")
    Copy-Item -LiteralPath "$source/taba.exe" -Destination $copy
    Copy-Item -LiteralPath "$source/engine/7z.dll" -Destination "$copy/engine"
    if((Get-FileHash -LiteralPath "$copy/engine/7z.dll").Hash -ne (Get-FileHash -LiteralPath 'engine/7z.dll').Hash){throw '独立构建后端错误'}
  }
  $term="$($standalone['terminal'])/taba.exe"
  $cli="$($standalone['cli-only'])/taba.exe"
  Invoke-TabaLogged "$log/pe-terminal.log" python @('scripts/pe_audit.py',$standalone['terminal'],'--variant','terminal')
  Invoke-TabaLogged "$log/pe-cli.log" python @('scripts/pe_audit.py',$standalone['cli-only'],'--variant','cli')
  Invoke-TabaLogged "$log/gate-terminal.log" python @('scripts/feature_gate.py',$term,'--variant','terminal')
  Invoke-TabaLogged "$log/gate-cli.log" python @('scripts/feature_gate.py',$cli,'--variant','cli')
  # Exercise the packaged processes from a separate working directory. Each harness
  # constrains only its own test child, never PATH for the shell or the system.
  $machine=[ordered]@{run=$id;sha256=$hash;bytes=(Get-Item -LiteralPath $zip).Length;os=[Environment]::OSVersion.VersionString;ps=$PSVersionTable.PSVersion.ToString();probe_skipped=$SkipDesktopProbe.IsPresent;files=@()}
  foreach($p in @($exe,"$portable/engine/7z.dll","$portable/engine/7z2606-src.tar.xz",$term,$cli)){
    $machine.files+=@([ordered]@{path=$p.Substring($root.Length+1);bytes=(Get-Item -LiteralPath $p).Length;sha256=(Get-FileHash -LiteralPath $p).Hash.ToLowerInvariant()})
  }
  $machine|ConvertTo-Json -Depth 8|Set-Content -LiteralPath "$log/package.json" -Encoding utf8NoBOM
  if (!$SkipDesktopProbe) {
    Invoke-TabaLogged "$log/desktop.log" python @('scripts/desktop_bench.py','--exe',$gui,'--large','--record')
  }
  Invoke-TabaLogged "$log/tui-benchmark.log" python @('scripts/bench.py','--exe',$exe,'--record')
  Invoke-TabaLogged "$log/range-benchmark.log" python @('scripts/range_bench.py',$exe,'--record')
  Invoke-TabaLogged "$log/tui.log" python @('-u','scripts/interactive.py',"tui-$id",'--exe',$exe,'--record')
  $ps=(Get-Process -Id $PID).Path
  $baseParams=@('-NoProfile','-NonInteractive','-File','scripts/verify.ps1')
  foreach($command in 'full','terminal','cli-only'){
    $bin=switch($command){'full' {$exe} 'terminal' {$term} 'cli-only' {$cli}}
    $parameters=$baseParams+@('-Exe',$bin,'-Run',"$command-$id")
    if ($command -eq 'cli-only'){$parameters+='-CliOnly'}
    Invoke-TabaLogged "$log/cli-$command.log" $ps $parameters
    Copy-Item -LiteralPath "qa/$command-$id/cli-results.json" -Destination "$log/cli-$command.json" -Force
  }
  Invoke-TabaLogged "$log/cross-prepare.log" python @('scripts/cross.py',"cross-$id",'--prepare',"full-$id","tui-$id")
  $env:TABA_CROSS_RUN="cross-$id"
  Invoke-TabaLogged "$log/gpui-cross.log" cargo @('test','--release','--locked','-p','taba-desktop','--','--test-threads=1','--nocapture')
  $env:TABA_CROSS_RUN=$null
  Invoke-TabaLogged "$log/cross.log" python @('-u','scripts/cross.py',"cross-$id",'--exe',$exe,'--record')
  Invoke-TabaLogged "$log/list-large.log" python @('scripts/list_probe.py',$exe)
  Invoke-TabaLogged "$log/manual-check.log" python @('scripts/test_manual.py',$exe)
  Invoke-TabaLogged "$log/security.log" python @('scripts/check_files.py',$exe)
  Invoke-TabaLogged "$log/crypto.log" python @('scripts/check_crypto.py',$exe)
  $artifacts=cargo test --locked -p taba-console --message-format=json --no-run | ForEach-Object {$_|ConvertFrom-Json}
  if ($LASTEXITCODE){throw '无法生成异常恢复测试'}
  $test=@($artifacts|Where-Object {$_.reason -eq 'compiler-artifact' -and $_.executable -and $_.target.name -eq 'taba'})
  if ($test.Count -ne 1){throw '找不到控制台测试程序'}
  Invoke-TabaLogged "$log/console-probes.log" python @('scripts/console_probes.py',$exe,'--test-bin',[IO.Path]::GetRelativePath($TabaRoot,$test[0].executable))
  Invoke-TabaLogged "$log/disconnect.log" python @('-u','scripts/disconnect.py',$exe)
  Invoke-TabaLogged "$log/terminal-edges.log" python @('scripts/terminal_edges.py','--exe',$exe,'--record')
  Invoke-TabaLogged "$log/extra-routes.log" python @('-u','scripts/extra_routes.py',$exe,'--record')
  Invoke-TabaLogged "$log/task-routes.log" python @('-u','scripts/task_routes.py',$exe,'--record')
  Invoke-TabaLogged "$log/partial.log" python @('-u','scripts/check_partial.py',$exe,'--record')
  Invoke-TabaLogged "$log/independent.log" python @('-u','scripts/interactive.py',"ind-$id",'--exe',$term)
  Copy-Item -LiteralPath "qa/ind-$id/casts/routes.json" -Destination "$log/independent.json" -Force
  Invoke-TabaLogged "$log/independent-crypto.log" python @('scripts/check_crypto.py',$cli)
  Invoke-TabaLogged "$log/evidence.log" python @('scripts/evidence.py','record')
  Invoke-TabaLogged "$log/replay.log" python @('scripts/replay.py')
  Invoke-TabaLogged "$log/replay-check.log" python @('scripts/replay.py','--check')
  $machine.finished=[DateTime]::UtcNow.ToString('o')
  $machine|ConvertTo-Json -Depth 8|Set-Content -LiteralPath "$log/package.json" -Encoding utf8NoBOM
  Write-Host "便携部署自动化通过。记录 $log，交互宿主为 GPUI TestPlatform 与 ConPTY。实机输入另见 docs/manual.md。"
} finally {
  $env:TABA_CROSS_RUN=$prevCross
  Exit-TabaProject
}

