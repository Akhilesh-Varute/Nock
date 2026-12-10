# Build Nock-<version>.msix for the Microsoft Store from target\release\nock.exe.
# The identity values come from Partner Center > Nock > Product management > Product identity.
# The Store signs the package, so the .msix uploaded there is unsigned.
param(
  [string]$IdentityName = $env:MSIX_IDENTITY_NAME,
  [string]$Publisher = $env:MSIX_PUBLISHER,
  [string]$PublisherDisplay = $(if ($env:MSIX_PUBLISHER_DISPLAY) { $env:MSIX_PUBLISHER_DISPLAY } else { "Akhilesh Varute" }),
  [string]$Out = "Nock-msix"
)
$ErrorActionPreference = "Stop"
if (-not $IdentityName -or -not $Publisher) { throw "Set -IdentityName and -Publisher (or MSIX_IDENTITY_NAME / MSIX_PUBLISHER) from Partner Center." }
$root = Resolve-Path "$PSScriptRoot\..\.."
$ver = (Select-String -Path "$root\Cargo.toml" -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$v4 = "$ver.0"  # the Store needs four parts, the last one 0

$stage = Join-Path $root "target\msix"
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force "$stage\assets" | Out-Null
Copy-Item "$root\target\release\nock.exe" $stage

# logos, scaled from the 256 px app icon
Add-Type -AssemblyName System.Drawing
$src = [System.Drawing.Image]::FromFile("$root\assets\icon256.png")
foreach ($l in @(@{n = "Square44x44Logo"; s = 44 }, @{n = "Square150x150Logo"; s = 150 }, @{n = "StoreLogo"; s = 50 })) {
  $bmp = New-Object System.Drawing.Bitmap $l.s, $l.s
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
  $g.DrawImage($src, 0, 0, $l.s, $l.s)
  $bmp.Save("$stage\assets\$($l.n).png", [System.Drawing.Imaging.ImageFormat]::Png)
  $g.Dispose(); $bmp.Dispose()
}
$src.Dispose()

$xml = (Get-Content "$PSScriptRoot\AppxManifest.xml" -Raw).
  Replace("{IDENTITY_NAME}", $IdentityName).
  Replace("{PUBLISHER}", [Security.SecurityElement]::Escape($Publisher)).
  Replace("{PUBLISHER_DISPLAY}", [Security.SecurityElement]::Escape($PublisherDisplay)).
  Replace("{VERSION}", $v4)
[IO.File]::WriteAllText("$stage\AppxManifest.xml", $xml, (New-Object System.Text.UTF8Encoding $false))

$makeappx = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin" -Recurse -Filter makeappx.exe |
  Where-Object FullName -like "*\x64\*" | Sort-Object FullName | Select-Object -Last 1 -ExpandProperty FullName
if (-not $makeappx) { throw "makeappx.exe not found: install the Windows 10/11 SDK." }
$msix = Join-Path $root "$Out-$ver.msix"
& $makeappx pack /o /d $stage /p $msix
if ($LASTEXITCODE) { throw "makeappx failed" }
Write-Host "Built $msix"
