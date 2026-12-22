# Safe, fail-closed 1-line PowerShell installer for Speconaut Customer CLI (`speconaut`).
# Usage:
#   irm https://www.speconaut.com/install.ps1 | iex
#   $env:SPECONAUT_VERSION = "v0.2.0"; irm https://www.speconaut.com/install.ps1 | iex
$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$Repo = if ($env:SPECONAUT_REPO) { $env:SPECONAUT_REPO } else { "thanakananukool-hash/speconaut-cli" }
$InstallDir = if ($env:SPECONAUT_INSTALL_DIR) { $env:SPECONAUT_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA "Speconaut\bin" }
$BinName = "speconaut.exe"

if (-not [Environment]::Is64BitOperatingSystem) {
  throw "Unsupported Windows architecture. Install from source: cargo install --git https://github.com/$Repo"
}

if ($env:SPECONAUT_VERSION) {
  $VerClean = $env:SPECONAUT_VERSION.TrimStart('v')
  $Tag = "v$VerClean"
} else {
  $Req = [System.Net.HttpWebRequest]::Create("https://github.com/$Repo/releases/latest")
  $Req.AllowAutoRedirect = $true
  $Req.UserAgent = "speconaut-installer/1.0"
  $Resp = $Req.GetResponse()
  $FinalUri = $Resp.ResponseUri.AbsoluteUri
  $Resp.Close()
  $Tag = ($FinalUri.TrimEnd('/') -split '/')[-1]
}

if ($Tag -notmatch '^v\d+\.\d+\.\d+([.-][0-9A-Za-z.]+)?$') {
  throw "Could not resolve a valid release tag (got '$Tag'). Check https://github.com/$Repo/releases."
}

$Ver = $Tag.Substring(1)
$Archive = "speconaut-$Ver-windows-x86_64.zip"
$ArchiveUrl = "https://github.com/$Repo/releases/download/$Tag/$Archive"
$SumsUrl = "https://github.com/$Repo/releases/download/$Tag/SHA256SUMS.txt"

$TmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("speconaut-install-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null

try {
  $ZipPath = Join-Path $TmpDir $Archive
  $SumsPath = Join-Path $TmpDir "SHA256SUMS.txt"

  Write-Host "Downloading Speconaut CLI $Tag (windows-x86_64)..."
  Invoke-WebRequest -Uri $ArchiveUrl -OutFile $ZipPath -UseBasicParsing
  Invoke-WebRequest -Uri $SumsUrl -OutFile $SumsPath -UseBasicParsing

  $Expected = $null
  foreach ($Line in Get-Content -Path $SumsPath) {
    $Parts = ($Line.Trim() -split '\s+')
    if ($Parts.Count -ge 2) {
      $Name = $Parts[1].TrimStart('*')
      if ($Name -eq $Archive) {
        $Expected = $Parts[0].ToLower()
        break
      }
    }
  }
  if (-not $Expected -or $Expected -notmatch '^[0-9a-f]{64}$') {
    throw "Missing or invalid SHA-256 entry for $Archive in SHA256SUMS.txt (fail-closed)."
  }

  $Actual = (Get-FileHash -Algorithm SHA256 -Path $ZipPath).Hash.ToLower()
  if ($Actual -ne $Expected) {
    throw "SHA-256 mismatch! Expected $Expected, got $Actual."
  }

  Add-Type -AssemblyName System.IO.Compression.FileSystem
  $Zip = [System.IO.Compression.ZipFile]::OpenRead($ZipPath)
  try {
    $Found = $false
    $DestBin = Join-Path $InstallDir $BinName
    foreach ($Entry in $Zip.Entries) {
      $FullName = $Entry.FullName
      if ($FullName.StartsWith("/") -or $FullName.StartsWith("\") -or $FullName.Contains("..") -or ($FullName.Length -ge 2 -and $FullName[1] -eq ":")) {
        throw "Refusing unsafe zip entry: $FullName"
      }
      if ($FullName -eq $BinName -or $FullName -eq "./$BinName") {
        $Found = $true
        [System.IO.Compression.ZipFileExtensions]::ExtractToFile($Entry, $DestBin, $true)
      }
    }
    if (-not $Found) {
      throw "Archive does not contain '$BinName' at root."
    }
  } finally {
    $Zip.Dispose()
  }

  if ($env:SPECONAUT_NO_MODIFY_PATH -ne "1") {
    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    if (-not $UserPath) { $UserPath = "" }
    $Segments = $UserPath -split ';' | Where-Object { $_ }
    if ($Segments -notcontains $InstallDir) {
      $NewPath = if ($UserPath.Trim()) { "$UserPath;$InstallDir" } else { $InstallDir }
      [Environment]::SetEnvironmentVariable("Path", $NewPath, "User")
      Write-Host "Added $InstallDir to your User PATH (restart terminal to pick it up)."
    }
  }

  $DestBin = Join-Path $InstallDir $BinName
  Write-Host "Installed $BinName -> $DestBin"
  & $DestBin --version
  Write-Host "Docs: https://www.speconaut.com/cli/"
} finally {
  if (Test-Path $TmpDir) {
    Remove-Item -Recurse -Force $TmpDir
  }
}
