#requires -Version 7.0
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'Use the pinned official Node/Go archives for your platform; this bootstrap is Windows-only.' }
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$lock = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'platform-toolchain.json') -Raw | ConvertFrom-Json
$tools = Join-Path $repo '.tooling/platform'
$null = [IO.Directory]::CreateDirectory($tools)
foreach ($ancestor in @($repo, (Join-Path $repo '.tooling'), $tools)) {
  if ((Get-Item -LiteralPath $ancestor).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Linked tool directory: $ancestor" }
}
function Install-PortableArchive([string]$Name, [string]$Url, [string]$Hash, [string]$Output) {
  $archive = Join-Path $tools $Name
  if (Test-Path -LiteralPath $archive) {
    $item = Get-Item -LiteralPath $archive
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Linked archive: $archive" }
  } else { Invoke-WebRequest -Uri $Url -OutFile $archive }
  $actual = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
  if ($actual -ne $Hash) { throw "Checksum mismatch; retained $archive" }
  if (-not (Test-Path -LiteralPath $Output)) {
    $null = [IO.Directory]::CreateDirectory($Output)
    Expand-Archive -LiteralPath $archive -DestinationPath $Output
  }
  if ((Get-Item -LiteralPath $Output).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Linked tool output: $Output" }
}
$nodeArchive = "node-v$($lock.node)-win-x64.zip"
$nodeBase = "https://nodejs.org/dist/v$($lock.node)"
$sums = (Invoke-WebRequest -Uri "$nodeBase/SHASUMS256.txt").Content
$nodeLine = @($sums -split "\r?\n" | Where-Object { $_ -match "^[a-f0-9]{64}\s+$([regex]::Escape($nodeArchive))$" })
if ($nodeLine.Count -ne 1) { throw 'Official Node checksum entry missing or ambiguous' }
$nodeHash = ($nodeLine[0] -split '\s+')[0]
if ($nodeHash -ne $lock.archives.PSObject.Properties[$nodeArchive].Value) { throw 'Official Node checksum differs from the lock' }
$goArchive = "go$($lock.go).windows-amd64.zip"
$goHash = $lock.archives.PSObject.Properties[$goArchive].Value
if ($goHash -notmatch '^[a-f0-9]{64}$') { throw 'Pinned Go checksum missing' }
Install-PortableArchive $nodeArchive "$nodeBase/$nodeArchive" $nodeHash (Join-Path $tools "node-$($lock.node)")
Install-PortableArchive $goArchive "https://go.dev/dl/$goArchive" $goHash (Join-Path $tools "go-$($lock.go)")
$node = Join-Path $tools "node-$($lock.node)/node-v$($lock.node)-win-x64/node.exe"
$go = Join-Path $tools "go-$($lock.go)/go/bin/go.exe"
if ((& $node --version) -ne "v$($lock.node)") { throw 'Portable Node version mismatch' }
if ((& $go version) -notmatch "^go version go$([regex]::Escape($lock.go)) windows/amd64$") { throw 'Portable Go version mismatch' }
$npmDirectory = Join-Path $tools "npm-$($lock.npm)"
$npm = Join-Path $npmDirectory 'node_modules/npm/bin/npm-cli.js'
if (-not (Test-Path -LiteralPath $npm)) {
  $bootstrapNpm = Join-Path ([IO.Path]::GetDirectoryName($node)) 'node_modules/npm/bin/npm-cli.js'
  $info = [Diagnostics.ProcessStartInfo]::new($node)
  $info.UseShellExecute = $false; $info.CreateNoWindow = $true
  foreach ($arg in @($bootstrapNpm,'install','--prefix',$npmDirectory,"npm@$($lock.npm)",'--ignore-scripts','--no-audit','--fund=false','--engine-strict=false')) {
    $info.ArgumentList.Add($arg)
  }
  $info.Environment['npm_config_cache'] = Join-Path $tools 'npm-cache'
  $target = [uri]'https://registry.npmjs.org'
  $proxy = [Net.WebRequest]::GetSystemWebProxy().GetProxy($target)
  if ($proxy -ne $target) {
    $info.Environment['HTTPS_PROXY'] = $proxy.AbsoluteUri
    $info.Environment['HTTP_PROXY'] = $proxy.AbsoluteUri
  }
  $process = [Diagnostics.Process]::Start($info)
  $process.WaitForExit()
  if ($process.ExitCode -ne 0) { throw 'Repository-local npm installation failed; evidence retained' }
}
if ((& $node $npm --version) -ne $lock.npm) { throw 'Portable npm version mismatch' }
[ordered]@{node=$node;npm=$npm;go=$go;nodeSha256=$nodeHash;goSha256=$goHash} | ConvertTo-Json
