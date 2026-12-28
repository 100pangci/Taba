#requires -Version 7.3
[CmdletBinding()]
param(
  [string]$Exe = (Join-Path $PSScriptRoot '..\target\release\taba.exe'),
  [string]$Run = ('CLI-' + [guid]::NewGuid().ToString('N').Substring(0,10)),
  [switch]$Samples,
  [switch]$CliOnly
)
$ErrorActionPreference = 'Stop'
$originalEncoding=[Console]::OutputEncoding
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
Set-StrictMode -Version Latest
$base = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$Exe = (Resolve-Path -LiteralPath $Exe).Path
if ($Run -notmatch '^[\p{L}\d _-]+$') { throw '测试根目录必须使用简单名称' }
$parent = Join-Path $base "qa\$Run"
if (Test-Path -LiteralPath $parent) {throw '测试根目录已存在，换一个 Run 名称'}
python (Join-Path $PSScriptRoot 'fixtures.py') $Run --routes cli
if ($LASTEXITCODE) {throw '样本生成失败'}
$dir = Join-Path $parent 'cli'
$report = [Collections.Generic.List[object]]::new()
$sampleRoot = Join-Path $base 'tests\samples'
[void](New-Item -ItemType Directory -Path $sampleRoot -Force)

# serde_json's object key order may vary with workspace feature unification.
# Normalize only object keys, preserving array order, JSON types and values.
function ConvertTo-TabaOrderedValue {
  param($Value)
  if ($Value -is [Collections.IDictionary]){
    $result=[ordered]@{}
    foreach($key in ($Value.Keys | Sort-Object -CaseSensitive)) {
      $result[$key]=ConvertTo-TabaOrderedValue $Value[$key]
    }
    return $result
  }
  if ($Value -is [array]) {
    $items=[Collections.Generic.List[object]]::new()
    foreach ($item in $Value) { $items.Add((ConvertTo-TabaOrderedValue $item)) }
    return ,$items.ToArray()
  }
  return $Value
}
function ConvertTo-TabaCanonicalJson([string]$Json) {
  $doc=ConvertFrom-Json -InputObject $Json -AsHashtable -Depth 100
  return ConvertTo-Json -InputObject (ConvertTo-TabaOrderedValue $doc) -Depth 100 -Compress
}
function Invoke-TabaCheck {
  param([string[]]$Arguments,[int]$Exit=0,[string]$ExpectedError='',[string]$Sample='',[string]$Program=$Exe,[switch]$Text)
  $si = [Diagnostics.ProcessStartInfo]::new($Program)
  foreach($s in $Arguments){$si.ArgumentList.Add($s)}
  $si.WorkingDirectory=$dir
  $si.UseShellExecute=$false
  $si.CreateNoWindow=$true
  $si.RedirectStandardInput=$si.RedirectStandardOutput=$si.RedirectStandardError=$true
  $si.StandardOutputEncoding=$si.StandardErrorEncoding=[Text.UTF8Encoding]::new($false,$true)
  $si.Environment['PATH'] = (Join-Path $env:WINDIR 'System32')
  $si.Environment['TMP']=$si.Environment['TEMP']=$parent
  $process=[Diagnostics.Process]::Start($si)
  try {
    $process.StandardInput.Close()
    $out=$process.StandardOutput.ReadToEndAsync()
    $err=$process.StandardError.ReadToEndAsync()
    if (!$process.WaitForExit(30000)){$process.Kill($true);throw "Taba 超时 $($Arguments[0])"}
    $stdout=$out.GetAwaiter().GetResult()
    $stderr=$err.GetAwaiter().GetResult()
    $status=$process.ExitCode
  } finally {$process.Dispose()}
  if ($status -ne $Exit){throw "命令 $Arguments 退出码 $status，期望 $Exit。$stderr $stdout"}
  $check=[ordered]@{arguments=$Arguments;exit=$status;stderr_length=$stderr.Length}
  if ($Text){
    if ($Exit -eq 0 -and ($stderr -or !$stdout)){throw "未取得输出 $Arguments"}
    if ($Exit -ne 0 -and ($stdout -or !$stderr)){throw "错误流异常 $Arguments"}
    $check['readable']=($stdout+$stderr).Trim().Replace($dir,'<cwd>')
    $report.Add($check);return $check['readable']
  }
  if ($stderr){throw "结构化结果混入诊断 $stderr"}
  # JsonDocument rejects concatenated JSON streams and extra text.
  $doc=[Text.Json.JsonDocument]::Parse([string]$stdout,[Text.Json.JsonDocumentOptions]::new())
  $doc.Dispose()
  $value=ConvertFrom-Json -InputObject $stdout -Depth 100
  foreach($field in 'schema_version','command','status','data','error'){
    if ($field -notin $value.PSObject.Properties.Name){throw "缺少 JSON 字段 $field"}
  }
  if ($value.schema_version -ne 1 -or $value.command -ne $Arguments[0]){throw "JSON 版本或命令错误 $Arguments"}
  $expectedStatus = switch($Exit){0 {'ok'} 4 {'partial'} 130 {'cancelled'} default {'error'}}
  if ($value.status -ne $expectedStatus){throw "status 错误 $Arguments"}
  if ($ExpectedError){
    if (!$value.error -or $value.error.code -ne $ExpectedError){throw "机器错误码错误 $Arguments $stdout"}
  } elseif ($value.error) {throw "意外错误 $stdout"}
  $check['result'] = (ConvertFrom-Json -InputObject ($stdout.Replace($dir.Replace('\','\\'),'<cwd>').Replace($parent.Replace('\','\\'),'<qa>')) -Depth 100)
  if ($Sample){
    $file=Join-Path $sampleRoot "$Sample.json"
    $json=$check['result'] | ConvertTo-Json -Depth 60
    if ($Samples){Set-Content -LiteralPath $file -Value $json -Encoding utf8NoBOM}
    $prior=ConvertTo-TabaCanonicalJson (Get-Content -LiteralPath $file -Raw)
    if ($prior -cne (ConvertTo-TabaCanonicalJson $json)){throw "接口发生变化，请检查 schema_version 和迁移说明 $Sample"}
  }
  $report.Add($check);return $value
}
function Assert-TabaPair([string]$Subdir){
  $path=Join-Path $dir $Subdir
  $expected=Get-Content -LiteralPath (Join-Path $parent 'expected.json') -Raw|ConvertFrom-Json -AsHashtable
  if (@(Get-ChildItem -LiteralPath $path -Force).Count -ne 2) {throw "输出数量不正确 $Subdir"}
  foreach ($name in $expected.Keys){
    if ((Get-FileHash -LiteralPath (Join-Path $path $name) -Algorithm SHA256).Hash -ne $expected[$name]){throw "文件不匹配 $name"}
  }
}
try{
  $help=Invoke-TabaCheck @('--help') -Text
  $version=Invoke-TabaCheck @('--version') -Text
  if ($version -notmatch '0\.1\.0' -or ($CliOnly -and $help -match '\btui\b')){throw '版本或特性错误'}
  foreach($cmd in 'list','test','extract','create'){
    $doc=Invoke-TabaCheck @($cmd,'--help','--json')
    if ($doc.data.text -notmatch '用法' -or $doc.data.text -notmatch '--password-stdin'){throw "业务命令帮助缺失 $cmd"}
  }
  $source='.\打印机驱动.zip'
  $list=Invoke-TabaCheck @('list',$source,'--json')
  if($list.data.entries.Count -ne 5 -or $list.data.entries[4].type -ne 'directory'){throw '目录清单不匹配'}
  [void](Invoke-TabaCheck @('test',$source) -Text)
  $selection=@('extract',$source,'--dest','.\CLI 输出','--base','Drivers/x64','--entry','打印机.inf','--entry','打印机.cat','--on-conflict')
  [void](Invoke-TabaCheck ($selection+@('fail','--json')) -Sample success)
  Assert-TabaPair 'CLI 输出'
  Copy-Item -LiteralPath (Join-Path $dir 'CLI 输出') -Destination (Join-Path $parent 'initial') -Recurse
  [void](Invoke-TabaCheck @('create','.\交付.7z','.\CLI 输出','.\说明.txt','--format','7z','--level','normal') -Text)
  [void](Invoke-TabaCheck @('test','.\交付.7z','--json'))
  [void](Invoke-TabaCheck @('create','.\交付.zip','.\CLI 输出','.\说明.txt','--format','zip','--level','normal','--json'))
  [void](Invoke-TabaCheck @('test','.\交付.zip','--json'))
  [void](Invoke-TabaCheck ($selection+@('fail','--json')) 3 conflict -Sample conflict)
  [void](Invoke-TabaCheck ($selection+@('skip','--json')) 4)
  Assert-TabaPair 'CLI 输出'
  $renamed=Invoke-TabaCheck ($selection+@('rename','--json'))
  if ($renamed.data.renamed.Count -ne 2){throw '自动改名失败'}
  [void](Invoke-TabaCheck ($selection+@('overwrite','--json')))
  [void](Invoke-TabaCheck @('extract',$source,'--base','Drivers/x64','--entry','不存在.inf','--dest','禁止输出','--json') 1 missing_entry -Sample missing-entry)
  [void](Invoke-TabaCheck @('extract',$source,'--entry','../错误','--dest','禁止输出','--json') 1 unsafe_path)
  [void](Invoke-TabaCheck @('extract',$source,'--base','不存在','--dest','禁止输出','--json') 1 missing_entry)
  [void](Invoke-TabaCheck @('extract',$source,'--entry','Drivers/*','--dest','禁止输出','--json') 1 unsafe_path)
  [void](Invoke-TabaCheck @('extract',$source,'--dest','禁止输出','--entry','--json') 2 usage)
  [void](Invoke-TabaCheck @('extract',$source,'--dest','禁止输出','--entry=--名称','--json') 1 missing_entry)
  if(Test-Path -LiteralPath (Join-Path $dir '禁止输出')){throw '无效请求意外写入目标'}
  [void](Invoke-TabaCheck @('create','.\交付.7z','.\说明.txt','--json') 3 conflict)
  [void](Invoke-TabaCheck @('create','.\素材\自身.zip','.\素材','--json') 1 unsafe_path)
  [void](Invoke-TabaCheck @('create','.\嵌套.7z','.\素材','--format','zip','--json') 2 invalid_option)
  [void](Invoke-TabaCheck @('extract',$source,'--json') 2 usage)
  [void](Invoke-TabaCheck @('list','--json') 2 usage)
  [void](Invoke-TabaCheck @('create','a.zip','--json') 2 usage)
  [void](Invoke-TabaCheck @('test','--json') 2 usage)
  [void](Invoke-TabaCheck @('extract',$source,'--dest','禁止输出','--entry','--password','--json') 2 usage)
  [void](Invoke-TabaCheck @('list',$source,'--password','--json') 2 usage)
  [void](Invoke-TabaCheck @('list',$source,'--password-stdin','--json') 2 invalid_option)
  [void](Invoke-TabaCheck @('test','.\不存在.zip','--json') 1 not_found)
  Set-Content -LiteralPath (Join-Path $dir '损坏.zip') -Value 'invalid input' -Encoding utf8NoBOM
  [void](Invoke-TabaCheck @('test','.\损坏.zip','--json') 1 corrupt)
  $usage=Invoke-TabaCheck -Arguments @() -Text
  if ($usage -notmatch 'help'){throw '无参重定向没有用法提示'}
  [void](Invoke-TabaCheck @('tui',$source) 2 -Text)
  [void](Invoke-TabaCheck @($source) 2 -Text)
  $lonely=Join-Path $parent 'no-backend\taba.exe'
  [void](New-Item -ItemType Directory -Path (Split-Path $lonely -Parent))
  Copy-Item -LiteralPath $Exe -Destination $lonely
  # A working-directory DLL must not be found as a fallback.
  [void](New-Item -ItemType Directory -Path (Join-Path $dir 'engine'))
  Copy-Item -LiteralPath (Join-Path $base 'engine\7z.dll') -Destination (Join-Path $dir 'engine')
  [void](Invoke-TabaCheck @('list',$source,'--json') 1 missing_engine -Program $lonely)
  $safe=Join-Path $parent 'sentinel'
  [void](New-Item -ItemType Directory -Path $safe)
  Set-Content -LiteralPath (Join-Path $safe '打印机.inf') -Value 'preserve' -NoNewline
  $junction=Join-Path $dir '链接'
  [void](New-Item -ItemType Junction -Path $junction -Target $safe)
  try {
    [void](Invoke-TabaCheck @('extract',$source,'--dest','链接\child','--on-conflict','overwrite','--json') 1 unsafe_path)
    [void](Invoke-TabaCheck @('extract',$source,'--dest','链接','--base','Drivers/x64','--on-conflict','overwrite','--json') 1 unsafe_path)
    if ((Get-Content -LiteralPath (Join-Path $safe '打印机.inf') -Raw) -ne 'preserve' -or @(Get-ChildItem -LiteralPath $safe).Count -ne 1){throw '目录链接越界'}
  } finally {
    if ((Get-Item -LiteralPath $junction).LinkType -eq 'Junction'){Remove-Item -LiteralPath $junction}
  }
  Write-Output "Taba CLI $($report.Count) 项通过，测试目录 $parent"
} finally {
  [Console]::OutputEncoding=$originalEncoding
  ConvertTo-Json -InputObject $report -Depth 70 | Set-Content -LiteralPath (Join-Path $parent 'cli-results.json') -Encoding utf8NoBOM
}
