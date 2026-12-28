$ErrorActionPreference = 'Stop'
python -I "$PSScriptRoot/backend.py" --windows
if ($LASTEXITCODE) { throw '7-Zip preparation failed' }
