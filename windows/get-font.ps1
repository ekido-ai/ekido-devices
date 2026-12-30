# Gets our typeface, Satoshi by the Indian Type Foundry, from its official site.
# Its licence (ITF Free Font License 2.0) allows using it in our own app, but not handing it out in a repository.
$ErrorActionPreference = "Stop"
$dir = Split-Path -Parent $MyInvocation.MyCommand.Path
$out = Join-Path $dir "assets\fonts\satoshi.ttf"
$expected = "02ad131926aa46d282b6af73ad2bcaecb0ec6ef3b830a2f08dcabef44f1140ff"

if ((Test-Path $out) -and ((Get-FileHash $out -Algorithm SHA256).Hash.ToLower() -eq $expected)) {
  Write-Host "Satoshi already ready."
  exit 0
}

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("ekido-satoshi-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $tmp | Out-Null
try {
  $zip = Join-Path $tmp "satoshi.zip"
  Invoke-WebRequest -Uri "https://api.fontshare.com/v2/fonts/download/satoshi" -OutFile $zip -UseBasicParsing
  Expand-Archive -Path $zip -DestinationPath $tmp -Force
  $ttf = Join-Path $tmp "Satoshi_Complete\Fonts\TTF\Satoshi-Variable.ttf"
  if (-not (Test-Path $ttf)) { throw "Satoshi-Variable.ttf not found inside download." }
  New-Item -ItemType Directory -Force -Path (Split-Path -Parent $out) | Out-Null
  Copy-Item -Path $ttf -Destination $out -Force
  $actual = (Get-FileHash $out -Algorithm SHA256).Hash.ToLower()
  if ($actual -ne $expected) {
    Remove-Item $out -Force
    throw "The font file hash does not match the checked copy."
  }
  Write-Host "Saved Satoshi to $out"
} finally {
  Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
