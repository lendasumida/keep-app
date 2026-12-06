$ErrorActionPreference = 'Stop'

# Le os argumentos de -File antes que o PowerShell interprete as opcoes do executavel.
$commandLine = [Environment]::GetCommandLineArgs()
$fileIndex = [Array]::IndexOf($commandLine, '-File')
$programIndex = $fileIndex + 2
if ($fileIndex -lt 0 -or $programIndex -ge $commandLine.Length) {
    throw 'Uso: powershell.exe -File .cargo/run-tests.ps1 <executavel> [argumentos]'
}
$program = (Resolve-Path -LiteralPath $commandLine[$programIndex]).ProviderPath

# ProcessStartInfo no Windows PowerShell recebe uma linha de comando, nao um vetor.
$arguments = for ($i = $programIndex + 1; $i -lt $commandLine.Length; $i++) {
    $escaped = $commandLine[$i] -replace '(\\*)"', '$1$1\"' -replace '(\\+)\z', '$1$1'
    '"' + $escaped + '"'
}

$testDir = Join-Path $env:LOCALAPPDATA 'Keep\cargo-tests'
[IO.Directory]::CreateDirectory($testDir) | Out-Null
$testProgram = Join-Path $testDir 'keep-tests.exe'
$lockPath = Join-Path $testDir 'run.lock'
$wait = [Diagnostics.Stopwatch]::StartNew()
$testLock = $null
try {
    while ($true) {
        try {
            if ($null -eq $testLock) {
                $testLock = [IO.File]::Open($lockPath, 'OpenOrCreate', 'ReadWrite', 'None')
            }
            [IO.File]::Copy($program, $testProgram, $true)
            break
        } catch [IO.IOException] {
            # O executavel tambem pode estar ocupado se o runner anterior foi encerrado.
            $win32Error = $_.Exception.GetBaseException().HResult -band 0xffff
            if ($win32Error -ne 32 -or $wait.Elapsed.TotalMinutes -ge 5) {
                throw
            }
            Start-Sleep -Milliseconds 100
        }
    }

    $start = New-Object Diagnostics.ProcessStartInfo
    $start.FileName = $testProgram
    $start.Arguments = $arguments -join ' '
    $start.UseShellExecute = $false
    $process = [Diagnostics.Process]::Start($start)
    try {
        $process.WaitForExit()
        $code = $process.ExitCode
    } finally {
        $process.Dispose()
    }
} finally {
    if ($null -ne $testLock) {
        $testLock.Dispose()
    }
}
exit $code
