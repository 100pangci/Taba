$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
$src = 'https://github.com/ip7z/7zip/releases/download/26.06'
[void](New-Item -ItemType Directory -Force .work/download,engine)
function Get-TabaArchive([string]$filename,[string]$hash){
  $p = ".work/download/$filename"
  if (!(Test-Path $p)) { Invoke-WebRequest "$src/$filename" -OutFile $p }
  if ((Get-FileHash $p).Hash -ne $hash){throw "Unexpected SHA256 for $filename"}
  return $p
}
$exe = Get-TabaArchive '7z2606-x64.exe' '9B697F65ECC2D9B0152F5EE96D72DDE522A7827690349D9307935DACF40F42EC'
$code = Get-TabaArchive '7z2606-src.tar.xz' 'A4E374C8F864F51DF48C2CFD0E1413EC3B2EA030DEAE852D6A655402EBB61AC4'
tar.exe -xf $exe -C engine 7z.dll License.txt
if ($LASTEXITCODE -ne 0 -or (Get-FileHash engine/7z.dll).Hash -ne '500DB9EB17F3C21B729BA41DD02ECFE1823DA05028C7E4BA129084CC74CC364E'){throw '7z.dll verification failed'}
tar.exe -xf $code -C engine --strip-components 1 DOC/copying.txt DOC/unRarLicense.txt
if ($LASTEXITCODE -ne 0){throw 'license extraction failed'}
Copy-Item -LiteralPath $code -Destination engine/7z2606-src.tar.xz -Force
