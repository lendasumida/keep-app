$ErrorActionPreference = 'Stop'
$stage = $PSScriptRoot
$job = Get-Content -LiteralPath (Join-Path $stage 'job.json') -Raw -Encoding UTF8 | ConvertFrom-Json
$backup = Join-Path $stage 'previous.exe'
$ready = Join-Path $stage 'ready'
$swapped = $false
try {
    # O processo pai pode demorar a salvar/encerrar. Nunca substitua um arquivo em uso.
    $parent = Get-Process -Id $job.pid -ErrorAction SilentlyContinue
    if ($parent -and -not $parent.WaitForExit(60000)) { throw 'O Keep não encerrou a tempo.' }
    if ((Get-FileHash -LiteralPath $job.payload -Algorithm SHA256).Hash.ToLowerInvariant() -ne $job.hash) {
        throw 'O pacote foi alterado após o download.'
    }
    if ($job.portable) {
        # Mesma unidade: File.Replace troca o executável e cria a cópia de recuperação.
        try {
            [IO.File]::Replace($job.payload, $job.target, $backup)
        } catch {
            # Alguns pendrives não suportam ReplaceFile. Não sobrescreva o original.
            if (Test-Path -LiteralPath $backup) { throw }
            [IO.File]::Move($job.target, $backup)
            try { [IO.File]::Move($job.payload, $job.target) } catch {
                [IO.File]::Move($backup, $job.target)
                throw
            }
        }
        $swapped = $true
    } else {
        $dir = Split-Path -Parent $job.target
        $setup = Start-Process -FilePath $job.payload -ArgumentList @(
            '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-',
            '/NORESTARTAPPLICATIONS', '/KEEPUPDATE=1', "/DIR=`"$dir`""
        ) -PassThru -Wait
        if ($setup.ExitCode -ne 0) { throw "O instalador retornou o código $($setup.ExitCode)." }
    }
    $app = Start-Process -FilePath $job.target -WorkingDirectory (Split-Path -Parent $job.target) `
        -ArgumentList @('--keep-update-ack', "`"$ready`"") -PassThru
    $deadline = [DateTime]::UtcNow.AddSeconds(45)
    while (-not (Test-Path -LiteralPath $ready)) {
        if ($app.HasExited -or [DateTime]::UtcNow -gt $deadline) { throw 'A nova versão não confirmou a inicialização.' }
        Start-Sleep -Milliseconds 200
    }
} catch {
    $message = $_.Exception.Message
    if ($swapped) {
        if ($app -and -not $app.HasExited) { Stop-Process -Id $app.Id -Force; $app.WaitForExit() }
        try {
            [IO.File]::Copy($backup, $job.target, $true)
        } catch {
            # Não apague a única cópia recuperável.
            Add-Type -AssemblyName System.Windows.Forms
            [System.Windows.Forms.MessageBox]::Show("Não foi possível restaurar o Keep. A cópia anterior está em $backup", 'Keep')
            exit 1
        }
    }
    Add-Type -AssemblyName System.Windows.Forms
    [System.Windows.Forms.MessageBox]::Show("A atualização não foi concluída: $message", 'Keep')
    Start-Process -FilePath $job.target -WorkingDirectory (Split-Path -Parent $job.target)
}
# Só apaga a pasta reservada desta atualização; nunca a pasta data.
Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
