#requires -Version 7.3
[CmdletBinding(DefaultParameterSetName='Prepare')]
param(
  [Parameter(Mandatory,ParameterSetName='Prepare')][switch]$Prepare,
  [Parameter(Mandatory,ParameterSetName='Check')][switch]$Check,
  [Parameter(Mandatory,ParameterSetName='Check')]
  [ValidatePattern('^manual-[a-f0-9]{8}$')][string]$Run,
  [Parameter(ParameterSetName='Check')][ValidateSet('all','gui-mouse','gui-keys','tui-mouse','tui-keys')][string]$Route='all',
  [Parameter(ParameterSetName='Check')][ValidateRange(0,4)][int]$Scenario=0
)
. "$PSScriptRoot/common.ps1"
Enter-TabaProject
try {
  if ($Prepare) {
    $Run='manual-' + [guid]::NewGuid().ToString('N').Substring(0,8)
    python scripts/manual.py prepare $Run | ForEach-Object { Write-Host $_ }
    if ($LASTEXITCODE){throw "准备失败，已保留诊断目录 qa\$Run"}
    Write-Host "此目录仅准备了数据。请按 docs/manual.md 分别操作四路，完成后核对文件。"
    Write-Host "pwsh -NoProfile -File scripts/manual.ps1 -Check -Run $Run"
    Write-Output (Join-Path $TabaRoot "qa\$Run")
  } else {
    python scripts/manual.py check $Run --route $Route --scenario $Scenario
    if ($LASTEXITCODE){throw "文件核对未通过。保留原件和测试输出 qa\$Run"}
  }
} finally {Exit-TabaProject}

