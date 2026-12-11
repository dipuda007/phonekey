# PhoneKey setup: downloads the two free tools PhoneKey uses into .\tools
#   - Android platform-tools (adb), from Google:  https://developer.android.com/tools/releases/platform-tools
#     (by downloading it you accept the Android SDK terms: https://developer.android.com/studio/terms)
#   - scrcpy (the phone screen on the PC), from GitHub: https://github.com/Genymobile/scrcpy (Apache-2.0)
# Run it through setup.bat, or:  powershell -ExecutionPolicy Bypass -File setup.ps1 [-Force]
param([switch]$Force)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$root = $PSScriptRoot
$tools = Join-Path $root 'tools'
New-Item -ItemType Directory -Force $tools | Out-Null
$ua = @{ 'User-Agent' = 'PhoneKey-setup' }

function Get-Zip($url, $name) {
  $tmp = Join-Path ([IO.Path]::GetTempPath()) ("phonekey-" + [guid]::NewGuid() + "-" + $name)
  Write-Host "  downloading $url"
  Invoke-WebRequest -Uri $url -OutFile $tmp -Headers $ua -UseBasicParsing
  return $tmp
}

# ---- adb
$adb = Join-Path $tools 'platform-tools\adb.exe'
if ((Test-Path $adb) -and -not $Force) {
  Write-Host "adb: already there ($adb)"
} else {
  Write-Host 'adb: getting Android platform-tools...'
  $zip = Get-Zip 'https://dl.google.com/android/repository/platform-tools-latest-windows.zip' 'platform-tools.zip'
  $old = Join-Path $tools 'platform-tools'
  if (Test-Path $old) { Remove-Item -Recurse -Force $old }
  Expand-Archive -Path $zip -DestinationPath $tools -Force
  Remove-Item -Force $zip
  if (-not (Test-Path $adb)) { throw 'adb.exe is not in the download' }
  Write-Host "adb: ok ($adb)"
}

# ---- scrcpy (checked against the SHA-256 sums published with the release)
$scrcpy = Join-Path $tools 'scrcpy\scrcpy.exe'
if ((Test-Path $scrcpy) -and -not $Force) {
  Write-Host "scrcpy: already there ($scrcpy)"
} else {
  try {
    Write-Host 'scrcpy: getting the latest release...'
    $rel = Invoke-RestMethod -Uri 'https://api.github.com/repos/Genymobile/scrcpy/releases/latest' -Headers $ua -UseBasicParsing
    $asset = $rel.assets | Where-Object { $_.name -like 'scrcpy-win64-*.zip' } | Select-Object -First 1
    $sums = $rel.assets | Where-Object { $_.name -eq 'SHA256SUMS.txt' } | Select-Object -First 1
    if (-not $asset) { throw 'no Windows 64-bit download in the latest release' }
    $zip = Get-Zip $asset.browser_download_url $asset.name
    if ($sums) {
      $text = (Invoke-WebRequest -Uri $sums.browser_download_url -Headers $ua -UseBasicParsing).Content
      if ($text -is [byte[]]) { $text = [Text.Encoding]::UTF8.GetString($text) }
      $line = ($text -split "`n") | Where-Object { $_.Trim().EndsWith($asset.name) } | Select-Object -First 1
      if (-not $line) { throw "no checksum for $($asset.name)" }
      $want = ($line.Trim() -split '\s+')[0].ToLower()
      $have = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLower()
      if ($want -ne $have) { Remove-Item -Force $zip; throw "checksum mismatch for $($asset.name)" }
      Write-Host '  checksum ok'
    }
    $unpack = Join-Path ([IO.Path]::GetTempPath()) ("phonekey-scrcpy-" + [guid]::NewGuid())
    Expand-Archive -Path $zip -DestinationPath $unpack -Force
    $top = Get-ChildItem $unpack -Directory | Select-Object -First 1
    $dest = Join-Path $tools 'scrcpy'
    if (Test-Path $dest) { Remove-Item -Recurse -Force $dest }
    Move-Item $top.FullName $dest
    Remove-Item -Recurse -Force $unpack, $zip
    Write-Host "scrcpy: ok ($scrcpy, $($rel.tag_name))"
  } catch {
    Write-Warning "scrcpy download failed: $($_.Exception.Message). PhoneKey still works; only the mirror (F7) stays off."
  }
}
Write-Host ''
Write-Host 'Done. Start PhoneKey.exe, turn on USB debugging on the phone and plug it in.'
