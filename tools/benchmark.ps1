#requires -Version 7.3
<#
Windows release benchmark. Only synthetic files in new temporary vaults are indexed.
pwsh -NoProfile -File tools/benchmark.ps1 -Binary .\ai-chat-sync.exe
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Binary,
    [ValidateRange(1, 15)] [int] $Rounds = 5
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'This benchmark reports Windows working sets.' }
$exe = (Resolve-Path -LiteralPath $Binary).Path
$temp = [IO.Directory]::CreateTempSubdirectory('ai-chat-sync-benchmark-')

function Start-BenchmarkProcess([string] $Root, [string[]] $Options) {
    $start = [Diagnostics.ProcessStartInfo]::new($exe)
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardError = $true
    $start.StandardOutputEncoding = [Text.Encoding]::UTF8
    foreach ($item in (@('--root', $Root, '--compact') + $Options)) {
        $start.ArgumentList.Add($item)
    }
    [Diagnostics.Process]::Start($start)
}

function Measure-BenchmarkCommand([string] $Root, [string[]] $Options) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $process = Start-BenchmarkProcess $Root $Options
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        $process.StandardInput.Close()
        $peak = 0L
        while (!$process.HasExited) {
            $process.Refresh()
            try { $peak = [Math]::Max($peak, $process.PeakWorkingSet64) }
            catch { if (!$process.HasExited) { throw } }
            if ($process.WaitForExit(3)) { break }
        }
        $watch.Stop()
        if ($process.ExitCode) { throw $stderr.Result }
        [pscustomobject]@{
            Ms = $watch.Elapsed.TotalMilliseconds
            PeakMiB = $peak / 1MB
            Output = ConvertFrom-Json -InputObject $stdout.Result -NoEnumerate
        }
    } finally { $process.Dispose() }
}

function Measure-IdleMcp([string] $Root) {
    $process = Start-BenchmarkProcess $Root @('mcp', '--no-watch')
    try {
        $process.StandardInput.WriteLine('{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}')
        $process.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}')
        $process.StandardInput.WriteLine('{"jsonrpc":"2.0","id":2,"method":"tools/list"}')
        foreach ($id in 1, 2) {
            $response = $process.StandardOutput.ReadLineAsync()
            if (!$response.Wait(10000)) { throw 'MCP handshake timed out' }
            $message = ConvertFrom-Json -InputObject $response.Result
            if ($message.id -ne $id -or !$message.result) { throw 'MCP handshake failed' }
        }
        if ($message.result.tools.name -notcontains 'search_sessions') { throw 'No search tool' }
        Start-Sleep -Milliseconds 500
        $process.Refresh()
        $process.WorkingSet64 / 1MB
    } finally {
        $process.StandardInput.Close()
        if (!$process.WaitForExit(5000)) { $process.Kill() }
        $process.Dispose()
    }
}

try {
    & $exe --version
    $env:PROCESSOR_IDENTIFIER
    $results = foreach ($round in 1..$Rounds) {
        $root = Join-Path $temp.FullName "vault-$round"
        $init = Measure-BenchmarkCommand $root @('init', '--all-projects', '--source', 'inbox')
        if ($init.Output.remote_configured -or $init.Output.sources.Count) { throw 'Unexpected sources or remote' }
        foreach ($n in 1..1000) {
            $folder = Join-Path $root "inbox/manual/demo-$($n % 10)"
            [void][IO.Directory]::CreateDirectory($folder)
            $body = "Session $n`n" + ("User: Check task $n.`nAssistant: Local build passed. Review the changed lines.`n" * 30)
            $needle = 'reference-{0:D4}' -f $n
            [IO.File]::WriteAllText((Join-Path $folder "$n.txt"), $body.Substring(0, 2048 - $needle.Length) + $needle)
        }
        $import = Measure-BenchmarkCommand $root @('sync', '--local-only')
        $rescan = Measure-BenchmarkCommand $root @('sync', '--local-only')
        $search = Measure-BenchmarkCommand $root @('search', 'reference-0537')
        if ($import.Output.sessions -ne 1000 -or $import.Output.updated -ne 1000 -or
            $rescan.Output.unchanged -ne 1000 -or $rescan.Output.updated -ne 0 -or
            $search.Output.Count -ne 1 -or $search.Output[0].project -ne 'demo-7') {
            throw 'Unexpected benchmark result'
        }
        [pscustomobject]@{
            ImportMs = $import.Ms
            RescanMs = $rescan.Ms
            SearchMs = $search.Ms
            ImportPeakMiB = $import.PeakMiB
            RescanPeakMiB = $rescan.PeakMiB
            SearchPeakMiB = $search.PeakMiB
            IdleMcpMiB = Measure-IdleMcp $root
        }
    }
    $results | Format-Table
    $median = [ordered]@{}
    foreach ($field in @($results)[0].PSObject.Properties.Name) {
        $values = @($results | ForEach-Object { $_.$field } | Sort-Object)
        $low = [int][Math]::Floor(($Rounds - 1) / 2)
        $high = [int][Math]::Floor($Rounds / 2)
        $median[$field] = [Math]::Round(($values[$low] + $values[$high]) / 2, 2)
    }
    "Medians across $Rounds rounds (CLI wall time including launch, sampled peak working sets, idle MCP working set)"
    [pscustomobject]$median | Format-List
} finally {
    $resolved = (Resolve-Path -LiteralPath $temp.FullName).ProviderPath
    if ($resolved -eq $temp.FullName -and
        (Split-Path $resolved -Parent) -eq [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetTempPath()) -and
        $temp.Name.StartsWith('ai-chat-sync-benchmark-')) {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
