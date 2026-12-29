#requires -Version 7.3
[CmdletBinding()]
param([switch]$SkipRender)
. "$PSScriptRoot/common.ps1"
Enter-TabaProject
try {
  if (!$IsWindows -or [Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'X64'){throw '需要 Windows x64'}
  & "$PSScriptRoot/backend.ps1"
  Assert-TabaBackend
  python scripts/parity.py --check
  if ($LASTEXITCODE){throw "命令对照表需要更新"}
  $env:TABA_CROSS_RUN=$null
  if ($env:RUSTUP_HOME -eq (Join-Path $TabaRoot '.work\rustup') -and
      !(Test-Path -LiteralPath "$env:RUSTUP_HOME\toolchains\1.101.0-x86_64-pc-windows-msvc\bin\rustc.exe")){
    rustup toolchain install 1.101.0-x86_64-pc-windows-msvc --profile minimal --component rustfmt,clippy --no-self-update
    if ($LASTEXITCODE){throw '未能在 .work 内准备 Rust 工具链'}
  }
  $log='evidence/build'
  [void](New-Item -ItemType Directory -Path $log -Force)
  $detail=@(rustc --version --verbose)
  if ($LASTEXITCODE -or !($detail -contains 'host: x86_64-pc-windows-msvc')){throw '请选择 Rust 1.101.0 MSVC x64'}
  $detail+=@(cargo --version;python --version;tar.exe --version)
  $detail+="PowerShell $($PSVersionTable.PSVersion)"
  $detail+=[Environment]::OSVersion.VersionString
  $detail+="Cargo.lock SHA256 $((Get-FileHash Cargo.lock).Hash)"
  $detail|Set-Content -LiteralPath "$log/environment.txt" -Encoding utf8NoBOM
  Invoke-TabaLogged "$log/fixtures.log" python @('scripts/gpui_data.py')
  $steps=[ordered]@{
    '01-format'='fmt --all -- --check'
    '02-clippy'='clippy --workspace --all-targets --locked'
    '02b-clippy-gui'='clippy --locked -p taba-console --all-targets --features gui'
    '03-tests'='test --workspace --locked'
    '03b-tests-gui'='test --locked -p taba-console --features gui'
    '04-release'='build --release --workspace --locked --features taba-console/gui'
    '05-terminal'='build --release --locked -p taba-console --target-dir target/terminal'
    '06-cli'='build --release --locked -p taba-console --no-default-features --target-dir target/cli-only'
    '07-tests-cli'='test --locked -p taba-console --no-default-features'
    '08-tree-terminal'='tree --locked -p taba-console -e normal,build'
    '09-tree-cli'='tree --locked -p taba-console --no-default-features -e normal,build'
  }
  foreach($step in $steps.GetEnumerator()){
    $file="$log/$($step.Key).log"
    if ($step.Key -in '05-terminal','06-cli' -and (Test-Path -LiteralPath $file)){
      # Preserve the first full compiler transcript when repeating a cached build.
      $prior=Get-Content -LiteralPath $file -Raw
      if ($prior -match 'Compiling windows-sys ' -and $prior -match 'exit=0'){
        Copy-Item -LiteralPath $file -Destination "$log/$($step.Key)-clean.log" -Force
      }
    }
    Invoke-TabaLogged $file cargo ($step.Value.Split(' '))
    if (Select-String -Path $file -Pattern '^warning:' -Quiet){throw "请修复编译警告，见 $file"}
  }
  $gui='\b(gpui\S*|wgpu\S*|vulkano\S*|ash|skia\S*|glutin\S*|gpui_renderer\S*) v\d'
  $term='\b(ratatui\S*|crossterm\S*|taba-classic) v\d'
  $audit=@()
  foreach ($kind in '05-terminal','06-cli','05-terminal-clean','06-cli-clean','08-tree-terminal','09-tree-cli'){
    if (!(Test-Path -LiteralPath "$log/$kind.log")){continue}
    $text=Get-Content -LiteralPath "$log/$kind.log" -Raw
    if ($text -match $gui){throw "发现图形依赖 $kind"}
    if ($kind -match 'cli' -and $text -match $term){throw "精简版出现终端依赖 $kind"}
    if ($kind -eq '08-tree-terminal' -and ($text -notmatch 'ratatui v' -or $text -notmatch 'crossterm v')){throw '终端版缺少界面'}
    $audit+="$kind gui_in_log=$($text -match $gui) tui_in_log=$($text -match $term) compiles=$([regex]::Matches($text,'Compiling ').Count)"
  }
  # 完整包必须带桌面界面，终端版与精简版必须不带，关联关系由特性开关决定。
  $release=Get-Content -LiteralPath "$log/04-release.log" -Raw
  if ($release -notmatch $gui){throw '完整包缺少桌面依赖'}
  if ($release -notmatch $term){throw '完整包缺少终端依赖'}
  $audit+="04-release gui_in_log=$($release -match $gui) tui_in_log=$($release -match $term) compiles=$([regex]::Matches($release,'Compiling ').Count)"
  $audit | Set-Content -LiteralPath "$log/isolation.txt" -Encoding utf8NoBOM
  # 运行时确认三种构建的界面特性与打包预期一致。
  Invoke-TabaLogged "$log/15-gate-full.log" python @('scripts/feature_gate.py','target/release/taba.exe','--variant','full')
  Invoke-TabaLogged "$log/16-gate-terminal.log" python @('scripts/feature_gate.py','target/terminal/release/taba.exe','--variant','terminal')
  Invoke-TabaLogged "$log/17-gate-cli.log" python @('scripts/feature_gate.py','target/cli-only/release/taba.exe','--variant','cli')
  Invoke-TabaLogged "$log/10-gpui-release.log" cargo @('test','--release','--locked','-p','taba-desktop','--','--test-threads=1')
  if (!$SkipRender){
    Invoke-TabaLogged "$log/11-d3d11.log" cargo @('test','--release','--locked','-p','taba-desktop','offscreen_windows_frames','--','--ignored','--nocapture','--test-threads=1')
  }
  Invoke-TabaLogged "$log/12-transactions.log" cargo @('test','--locked','-p','taba-core','--test','transactions','--','--nocapture','--test-threads=1')
  Invoke-TabaLogged "$log/13-notices.log" python @('scripts/notices.py')
  Invoke-TabaLogged "$log/14-classic.log" cargo @('test','--locked','-p','taba-classic','--','--nocapture','--test-threads=1')
  $manifestArgs=@('scripts/evidence.py','build')
  if ($SkipRender){$manifestArgs+='--skip-render'}
  python @manifestArgs
  if ($LASTEXITCODE){throw '构建证据核对失败'}
  Write-Host "Windows 构建通过。日志在 $log"
} finally {Exit-TabaProject}

