# Alchemist - Windows build (distributable executable + installer)
# Produces a standalone alchemist.exe and an NSIS installer, then copies the
# installer and its checksum to release-assets/ ready to attach to a release.
# The macOS counterpart is scripts/release-local.sh.
#
# Output:
#   src-tauri/target/release/alchemist.exe
#   release-assets/Alchemist_<version>_x64-setup.exe
#   release-assets/alchemist-windows-sha256.txt
#
# Usage:
#   ./build-windows.ps1              # test, build, package
#   ./build-windows.ps1 -SkipTests   # build and package only
#
# Attach to an existing release:
#   gh release upload vX.Y.Z (Get-ChildItem release-assets\*_x64-setup.exe) release-assets\alchemist-windows-sha256.txt

param([switch]$SkipTests)

$ErrorActionPreference = "Stop"
Set-Location -Path $PSScriptRoot

# $ErrorActionPreference does not stop on a failing program, so check each one.
function Invoke-Step($label, [scriptblock]$command) {
    Write-Host "`n==> $label" -ForegroundColor Cyan
    & $command
    if ($LASTEXITCODE -ne 0) {
        Write-Host "[X] $label failed (exit code $LASTEXITCODE)." -ForegroundColor Red
        exit 1
    }
}

foreach ($tool in @("node", "npm", "cargo")) {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
        Write-Host "[X] '$tool' not found. See run-windows.ps1 for prerequisite setup." -ForegroundColor Red
        exit 1
    }
}

# Always install from the lockfile: a node_modules left over from an older
# checkout would otherwise be used as it is.
Invoke-Step "Install frontend dependencies" { npm ci }

if (-not $SkipTests) {
    Invoke-Step "Frontend tests" { npm test }
    Invoke-Step "Rust tests" { cargo test --locked --manifest-path src-tauri\Cargo.toml }
}

# Clear this version's previous installer so the one packaged below is new.
$version = (Get-Content "src-tauri\tauri.conf.json" -Raw | ConvertFrom-Json).version
$installerName = "Alchemist_${version}_x64-setup.exe"
$installer = "src-tauri\target\release\bundle\nsis\$installerName"
if (Test-Path $installer) { Remove-Item $installer -Force }

# The compilers store source paths in the app, which would publish this PC's
# user name and folders. Replace them with neutral names.
# (Rust 1.101 adds the "trim-paths" profile setting, which can replace the Rust part.)
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
$shortCargoHome = (New-Object -ComObject Scripting.FileSystemObject).GetFolder($cargoHome).ShortPath
$oldRustFlags = $env:CARGO_ENCODED_RUSTFLAGS
$oldCFlags = $env:CFLAGS
$oldEscaped = $env:CC_SHELL_ESCAPED_FLAGS
try {
    # When several prefixes match, the last one wins, so the general one is first.
    $env:CARGO_ENCODED_RUSTFLAGS = @(
        "--remap-path-prefix=$env:USERPROFILE=~",
        "--remap-path-prefix=$cargoHome=/cargo",
        "--remap-path-prefix=$PSScriptRoot=."
    ) -join [char]0x1f
    $env:CC_SHELL_ESCAPED_FLAGS = "1"
    $env:CFLAGS = "'/d1trimfile:$cargoHome\' '/d1trimfile:$shortCargoHome\'"
    Invoke-Step "Build app and installer" { npm run tauri build -- --bundles nsis --ci }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $oldRustFlags
    $env:CFLAGS = $oldCFlags
    $env:CC_SHELL_ESCAPED_FLAGS = $oldEscaped
}

# Stop if a private path is still in the app, as single-byte or UTF-16 text.
$bytes = [IO.File]::ReadAllBytes("$PSScriptRoot\src-tauri\target\release\alchemist.exe")
$text = [Text.Encoding]::GetEncoding(28591).GetString($bytes)
foreach ($private in @("\Users\$env:USERNAME", $env:USERPROFILE, $PSScriptRoot)) {
    foreach ($form in @($private, $private.Replace("\", "/"), ($private.ToCharArray() -join "`0"))) {
        if ($text.IndexOf($form, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
            Write-Host "[X] The app contains a path from this PC: $private" -ForegroundColor Red
            exit 1
        }
    }
}
Write-Host "No paths from this PC in the app." -ForegroundColor Green

if (-not (Test-Path $installer)) {
    Write-Host "[X] Installer not found: $installer" -ForegroundColor Red
    exit 1
}

New-Item -ItemType Directory -Force -Path "release-assets" | Out-Null
Copy-Item $installer "release-assets" -Force
$hash = (Get-FileHash $installer -Algorithm SHA256).Hash.ToLower()
# End the line with LF only: sha256sum and shasum cannot read CRLF.
[IO.File]::WriteAllText("$PSScriptRoot\release-assets\alchemist-windows-sha256.txt", "$hash  $installerName`n")

Write-Host "`nBuild complete:" -ForegroundColor Green
Write-Host "  src-tauri\target\release\alchemist.exe"
Write-Host "  release-assets\$installerName"
Write-Host "  SHA-256 $hash"
