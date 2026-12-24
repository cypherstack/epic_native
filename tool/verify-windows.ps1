# Release build of epic-ffi for x86_64-pc-windows-msvc with the host
# toolchain (rustup with the MSVC linker), and the export gate: 31 epic_
# functions and no epic_test_ ones. To verify the dnix release instead, run
# dart tool/verify_release.dart windows from packages/epic_native.
#
#   tool\verify-windows.ps1 [-Flutter]
#
# -Flutter also builds the example app for Windows when flutter is on PATH.
# The epic-wallet and epic-node forks are fetched from github.com/cypherstack.
param(
  [switch]$Flutter
)
# Native tools write progress to stderr (rustup's "info:" lines), which
# PowerShell 5.1 would turn into terminating errors under 'Stop' when the
# output is redirected. Exit codes are checked explicitly instead.
$ErrorActionPreference = 'Continue'
$root = Split-Path -Parent $PSScriptRoot
$env:CARGO_NET_GIT_FETCH_WITH_CLI = 'true'

Write-Output '== host'
rustc --version; cargo --version
$fail = $false

Set-Location "$root\packages\epic_native\rust"
Write-Output '== cargo build --release --target x86_64-pc-windows-msvc'
cargo build -p epic-ffi --release --locked --target x86_64-pc-windows-msvc
if ($LASTEXITCODE -ne 0) { Write-Output 'BUILD_FAIL'; $fail = $true }
else {
  $dll = "target\x86_64-pc-windows-msvc\release\epic_ffi.dll"
  # llvm-readobj ships with rustup's llvm-tools component.
  rustup component add llvm-tools 2>$null | Out-Null
  $sysroot = (rustc --print sysroot).Trim()
  $readobj = Get-ChildItem -Path "$sysroot\lib\rustlib" -Recurse -Filter llvm-readobj.exe | Select-Object -First 1
  if (-not $readobj) { Write-Output 'NO_LLVM_READOBJ'; $fail = $true }
  else {
    $exports = & $readobj.FullName --coff-exports $dll | Select-String 'Name: (epic_\w+)' | ForEach-Object { $_.Matches[0].Groups[1].Value }
    $std = @($exports | Where-Object { $_ -notlike 'epic_test_*' }).Count
    $test = @($exports | Where-Object { $_ -like 'epic_test_*' }).Count
    Write-Output "exports epic_ffi.dll: $std standard, $test test symbols"
    if ($std -ne 31 -or $test -ne 0) { Write-Output 'EXPORT_FAIL'; $fail = $true }
  }
}

if ($Flutter -and (Get-Command flutter -ErrorAction SilentlyContinue)) {
  Write-Output '== flutter build windows (example)'
  Set-Location $root
  dart pub get | Out-Null
  Set-Location "$root\packages\epic_native\example"
  flutter build windows
  if ($LASTEXITCODE -ne 0) { Write-Output 'FLUTTER_FAIL'; $fail = $true }
}

if ($fail) { Write-Output 'VERIFY_WINDOWS_FAIL'; exit 1 } else { Write-Output 'VERIFY_WINDOWS_OK' }
