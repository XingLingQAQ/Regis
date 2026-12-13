param(
    [string]$TargetDir = $env:CARGO_TARGET_DIR,
    [string]$Destination
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).Path
if (!$TargetDir) { $TargetDir = Join-Path $root 'target' }
$TargetDir = [IO.Path]::GetFullPath($TargetDir)
$manifest = Join-Path $root 'Cargo.toml'
$lock = Join-Path $root 'Cargo.lock'
$lockHash = (Get-FileHash -LiteralPath $lock).Hash
function Get-Inputs {
    $files = @(Get-Item -LiteralPath $manifest, $lock, (Join-Path $root 'assets\regis.ico'))
    $files += Get-ChildItem -LiteralPath (Join-Path $root 'crates') -File -Recurse |
        Where-Object { $_.Name -eq 'Cargo.toml' -or $_.Extension -in '.rs', '.rc', '.ico', '.manifest' }
    foreach ($item in $files | Sort-Object FullName) {
        '{0} {1}' -f $item.FullName.Substring($root.Length + 1), (Get-FileHash -LiteralPath $item.FullName).Hash
    }
}
$inputs = @(Get-Inputs)
$compiler = (& rustc --version)
if ($LASTEXITCODE -ne 0) { throw 'Rust toolchain unavailable' }
Push-Location -LiteralPath $root
try {
    $results = & cargo build --locked --offline --release --manifest-path $manifest --target-dir $TargetDir -p regis-app -p regis-cli-shim --bin regis --bin regis-com --message-format=json-render-diagnostics
    if ($LASTEXITCODE -ne 0) { throw 'Locked offline build of the release pair failed' }
} finally {
    Pop-Location
}
if (Compare-Object $inputs @(Get-Inputs)) { throw 'Source or lockfile changed during build; retry from one revision' }
$bins = @{}
foreach ($line in $results) {
    $record = $line | ConvertFrom-Json
    if ($record.reason -eq 'compiler-artifact' -and $record.executable -and $record.target.name -in 'regis','regis-com') {
        $bins[$record.target.name] = $record.executable
    }
}
if ($bins.Count -ne 2) { throw 'Missing executable in Cargo build results' }
$metadata = & cargo metadata --manifest-path $manifest --locked --offline --no-deps --format-version 1 | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'Unable to verify versions' }
$versions = @($metadata.packages | Where-Object { $_.name -in 'regis-app','regis-cli-shim' } | ForEach-Object { $_.version })
if ($versions.Count -ne 2 -or $versions[0] -ne $versions[1]) { throw 'Version mismatch' }
if ((Get-Item -LiteralPath $bins['regis-com']).Length -gt 150000) { throw 'Compact regis.com exceeds 150 KB' }
$nonce = [guid]::NewGuid().ToString('N')
if (!$Destination) { $Destination = Join-Path $TargetDir ("release\Regis-" + $versions[0] + '-' + $nonce) }
$Destination = [IO.Path]::GetFullPath($Destination)
if (Test-Path -LiteralPath $Destination) { throw 'Refusing to overwrite an existing package' }
$stage = "$Destination.staging-$nonce"
New-Item -ItemType Directory -Path $stage -ErrorAction Stop | Out-Null
$hashes = [ordered]@{}
foreach ($name in 'regis','regis-com') {
    $fileName = if ($name -eq 'regis') { 'regis.exe' } else { 'regis.com' }
    $path = Join-Path $stage $fileName
    [IO.File]::Copy($bins[$name],$path,$false)
    $hashes[$fileName] = (Get-FileHash -LiteralPath $path).Hash
    if ($hashes[$fileName] -ne (Get-FileHash -LiteralPath $bins[$name]).Hash) { throw "Copy verification failed: $fileName" }
}
[ordered]@{version=$versions[0]; rustc=$compiler; cargoLockSHA256=$lockHash; files=$hashes; source=$inputs} |
    ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $stage 'build.json') -Encoding UTF8
[IO.Directory]::Move($stage,$Destination)
Write-Output $Destination
