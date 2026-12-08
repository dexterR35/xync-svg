$ErrorActionPreference = 'Stop'
$buildTools = Join-Path $env:LOCALAPPDATA 'xync-svg-build'
if (Test-Path -LiteralPath "$buildTools\kit.exe") {
    $env:RUSTUP_HOME = "$buildTools\rustup"
    $env:CARGO_HOME = "$buildTools\cargo"
    $env:PATH = "$buildTools\cargo\bin;$buildTools\npm\node_modules\.bin;$buildTools\py\Scripts;$env:PATH"
    $activation = & "$buildTools\kit.exe" setup --dir "$buildTools\msvc" --script --shell powershell
    if ($LASTEXITCODE) { throw 'MSVC setup failed.' }
    Invoke-Expression ($activation -join [Environment]::NewLine)
    $env:CMAKE_GENERATOR = 'Ninja'
}

$env:CARGO_PROFILE_RELEASE_DEBUG = '0'
Push-Location (Join-Path $PSScriptRoot 'app')
try {
    & bun install --frozen-lockfile
    if ($LASTEXITCODE) { throw 'Frontend dependency installation failed.' }
    & bun x tauri build --config src-tauri/tauri.release.conf.json
    if ($LASTEXITCODE) { throw 'Windows packaging failed.' }
} finally {
    Pop-Location
}
