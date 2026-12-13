param(
    [Parameter(Mandatory=$true)][string]$Package,
    [ValidateRange(1000,60000)][int]$TimeoutMs = 10000
)
$ErrorActionPreference = "Stop"
$shim = (Resolve-Path -LiteralPath (Join-Path $Package 'regis.com')).Path
$info = Get-Content -LiteralPath (Join-Path $Package 'build.json') -Raw -Encoding utf8 | ConvertFrom-Json
foreach ($name in 'regis.exe','regis.com') {
    if ($info.files.$name -ne (Get-FileHash -LiteralPath (Join-Path $Package $name)).Hash) {
        throw "Unexpected packaged binary: $name"
    }
}
$directory = Join-Path ([IO.Path]::GetTempPath()) ("regis-shim-" + [Guid]::NewGuid())
New-Item -ItemType Directory -Path $directory | Out-Null
try {
    $source = @'
use std::io::{Read, Write};
fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    println!("args:{}", std::env::args().skip(1).collect::<Vec<_>>().join("|"));
    print!("stdin:{input}");
    std::io::stdout().flush().unwrap();
    eprintln!("stderr:preserved{}", "x".repeat(131072));
    std::process::exit(0xdead_beefu32 as i32);
}
'@
    $sourcePath = Join-Path $directory "child.rs"
    [IO.File]::WriteAllText($sourcePath, $source)
    rustc --edition 2024 -C opt-level=z -C panic=abort $sourcePath -o (Join-Path $directory "regis.exe")
    if ($LASTEXITCODE -ne 0) { throw "Child fixture build failed" }
    Copy-Item $shim (Join-Path $directory "regis.com")
    $start = New-Object Diagnostics.ProcessStartInfo
    $start.FileName = Join-Path $directory "regis.com"
    $start.Arguments = '"space argument" "quote\"inside" "" "' + [char]0x540D + '"'
    $start.UseShellExecute = $false
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.StandardOutputEncoding = [Text.UTF8Encoding]::new($false)
    $start.StandardErrorEncoding = [Text.UTF8Encoding]::new($false)
    $process = [Diagnostics.Process]::Start($start)
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $stdoutTask = $process.StandardOutput.ReadToEndAsync()
    $stderrTask = $process.StandardError.ReadToEndAsync()
    $process.StandardInput.Write("input payload")
    $process.StandardInput.Close()
    if (-not $process.WaitForExit([Math]::Max(0,[int]($TimeoutMs-$clock.ElapsedMilliseconds)))) {
        if (!$process.HasExited) { $process.Kill() }
        throw "Private forwarding fixture exceeded the process deadline"
    }
    if (![Threading.Tasks.Task]::WaitAll([Threading.Tasks.Task[]]@($stdoutTask,$stderrTask),[Math]::Max(0,[int]($TimeoutMs-$clock.ElapsedMilliseconds)))) {
        throw "Private fixture streams did not close by the deadline"
    }
    $stdout = $stdoutTask.Result
    $stderr = $stderrTask.Result
    if ($process.ExitCode -ne -559038737) { throw "Exit code changed: $($process.ExitCode)" }
    if (-not $stdout.Contains(('args:space argument|quote"inside||' + [char]0x540D))) { throw "Arguments changed: $stdout" }
    if (-not $stdout.Contains('stdin:input payload')) { throw "stdin was not inherited" }
    if (-not $stderr.Contains('stderr:preserved')) { throw "stderr was not inherited" }
    Write-Output "PASS: UTF-16 command line, stdin/stdout/stderr, wait, full 32-bit exit code"
} finally {
    if ($process) { $process.Dispose() }
    $resolved = (Get-Item -LiteralPath $directory)
    $root = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\')
    if ($resolved.Parent.FullName -ne $root -or $resolved.Name -notmatch '^regis-shim-[0-9a-f-]{36}$' -or
        ($resolved.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "Unsafe fixture cleanup path" }
    foreach ($name in 'regis.com','regis.exe','regis.pdb','child.rs') {
        $path = Join-Path $resolved.FullName $name
        if (Test-Path -LiteralPath $path -PathType Leaf) { Remove-Item -LiteralPath $path -Force }
    }
    [IO.Directory]::Delete($resolved.FullName, $false)
}
