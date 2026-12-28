#requires -Version 7.3
$TabaRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
Set-StrictMode -Version Latest

function Enter-TabaProject {
  $script:TabaNativeEncoding=[Console]::OutputEncoding
  [Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
  $script:BeforeTaba = @{}
  foreach ($k in @('TMP','TEMP','RUSTUP_HOME','CARGO_TERM_COLOR','PYTHONIOENCODING','PYTHONUTF8','CARGO_TARGET_DIR','TABA_CROSS_RUN')){
    $script:BeforeTaba[$k] = [Environment]::GetEnvironmentVariable($k,'Process')
  }
  Push-Location -LiteralPath $TabaRoot
  foreach ($dir in 'qa','.work','evidence','dist') {
    [void](New-Item -ItemType Directory -Force -Path $dir)
    if ((Get-Item -LiteralPath $dir).Attributes -band [IO.FileAttributes]::ReparsePoint){throw "输出目录不得为链接 $dir"}
  }
  $env:TMP=$env:TEMP=(Resolve-Path qa).Path
  $env:CARGO_TERM_COLOR='never'
  $env:PYTHONIOENCODING='utf-8'
  $env:PYTHONUTF8='1'
  $env:CARGO_TARGET_DIR=$null
  $toolchain='1.101.0-x86_64-pc-windows-msvc'
  $defaultHome=if ($env:RUSTUP_HOME){$env:RUSTUP_HOME}else{Join-Path $HOME '.rustup'}
  $projectHome=Join-Path $TabaRoot '.work\rustup'
  if ((Test-Path -LiteralPath "$projectHome\toolchains\$toolchain\bin\rustc.exe") -or
      !(Test-Path -LiteralPath "$defaultHome\toolchains\$toolchain\bin\rustc.exe")){
    $env:RUSTUP_HOME=$projectHome
  }
}
function Exit-TabaProject {
  foreach ($k in $script:BeforeTaba.Keys) {
    [Environment]::SetEnvironmentVariable($k,$script:BeforeTaba[$k],'Process')
  }
  [Console]::OutputEncoding=$script:TabaNativeEncoding
  Pop-Location
}

function Invoke-TabaLogged {
  param([string]$File,[string]$Program,[string[]]$Parameters)
  $full=[IO.Path]::GetFullPath((Join-Path $TabaRoot $File))
  if (!$full.StartsWith($TabaRoot+'\evidence\',[StringComparison]::OrdinalIgnoreCase)){throw "无效日志路径 $File"}
  [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($full))
  $cmdName=[IO.Path]::GetFileName($Program)
  Write-Host "$cmdName $Parameters"
  $timer=[Diagnostics.Stopwatch]::StartNew()
  $writer=[IO.StreamWriter]::new($full,$false,[Text.UTF8Encoding]::new($false))
  try {
    $writer.WriteLine("Taba | $cmdName $Parameters")
    $writer.Flush()
    & $Program @Parameters 2>&1 | ForEach-Object {
      $line=([string]$_).Replace($HOME,'<profile>').Replace($TabaRoot,'<workspace>')
      $writer.WriteLine($line)
      if ($line -match '^(error|warning|test result|FAILED|Traceback|.*编译失败|.*通过|.*失败)' -or $line -match '^\s*Finished ') {
        Write-Host $line
        $writer.Flush()
      }
    }
    $status=$LASTEXITCODE
    $writer.WriteLine("exit=$status elapsed_ms=$($timer.ElapsedMilliseconds)")
    if ($status -ne 0) {throw "执行失败，见 $File"}
  } finally {
    $writer.Dispose()
  }
}

function Assert-TabaBackend {
  $checks=@{
    '7z.dll'='500DB9EB17F3C21B729BA41DD02ECFE1823DA05028C7E4BA129084CC74CC364E'
    '7z2606-src.tar.xz'='A4E374C8F864F51DF48C2CFD0E1413EC3B2EA030DEAE852D6A655402EBB61AC4'
    'License.txt'='519AC0A4BDED9C18EA02E0AFB71F663D8C47373BD9FACD3AC96A79F51D77765D'
    'COPYING.txt'='1E7E6BAE5A5BDE32F1AE5A7C37A082D1AB03CF89354F7F936AC40BE9E39A6531'
    'unRarLicense.txt'='17BD9FA4399092C777536FFF045B41DF76EC9D2AC4C9B8E7345D3B8B6CCC7976'
  }
  foreach ($pair in $checks.GetEnumerator()) {
    if ((Get-FileHash -LiteralPath (Join-Path 'engine' $pair.Key)).Hash -ne $pair.Value){
      throw "引擎或许可证不符 $($pair.Key)，请检查 scripts/backend.ps1"
    }
  }
}

