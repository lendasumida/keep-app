$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type -Name Panel -Namespace Keep -MemberDefinition '[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool IsWindowVisible(System.IntPtr h);'
$inputPipe = [IO.StreamReader]::new([Console]::OpenStandardInput())
$links = @($inputPipe.ReadLine(), $inputPipe.ReadLine())
function PrivateText([string]$link) {
    $data = New-Object Windows.Forms.DataObject
    $data.SetText($link)
    foreach ($format in 'ExcludeClipboardContentFromMonitorProcessing','CanIncludeInClipboardHistory','CanUploadToCloudClipboard') {
        $data.SetData($format, $false, [IO.MemoryStream]::new([byte[]](0,0,0,0)))
    }
    return $data
}
function ClearInvite {
    try {
        if ($links -contains [Windows.Forms.Clipboard]::GetText()) {
            [Windows.Forms.Clipboard]::Clear()
        }
    } catch {}
}
$window = New-Object Windows.Forms.Form
$window.Text = 'Keep | Teste de rede'
$window.StartPosition = 'CenterScreen'
$window.ClientSize = [Drawing.Size]::new(480, 240)
$window.Font = [Drawing.Font]::new('Segoe UI', 11)
$window.FormBorderStyle = 'FixedDialog'
$window.MaximizeBox = $false
$info = New-Object Windows.Forms.Label
$info.SetBounds(20,15,440,55)
$info.Text = "Envie cada convite em privado. Cliquem em Entrar em ate 6 minutos. Fechar esta janela cancela o teste."
$window.Controls.Add($info)
foreach ($index in 0,1) {
    $button = New-Object Windows.Forms.Button
    $button.SetBounds(20,(76 + 60 * $index),440,50)
    $button.Text = @('Copiar convite do amigo | PC Full HD', 'Copiar meu convite | Android 4G')[$index]
    $button.Tag = $index
    $button.Add_Click({
        param($sender,$eventArgs)
        try {
            [Windows.Forms.Clipboard]::SetDataObject((PrivateText $links[$sender.Tag]), $false)
            $status.Text = @('Convite do PC copiado.', 'Convite do Android copiado.')[$sender.Tag]
        } catch { $status.Text = 'Tente copiar novamente.' }
    })
    $window.Controls.Add($button)
}
$status = New-Object Windows.Forms.Label
$status.SetBounds(20,200,440,30)
$window.Controls.Add($status)
$timer = New-Object Windows.Forms.Timer
$timer.Interval = 300
$nextLine = $inputPipe.ReadLineAsync()
$timer.Add_Tick({
    if (!$nextLine.IsCompleted) { return }
    if ($nextLine.Result -ne 'paired') {
        $timer.Stop()
        $window.Close()
        return
    }
    ClearInvite
    $window.Controls[1].Enabled = $false
    $window.Controls[2].Enabled = $false
    $info.Text = 'Os dois participantes entraram. Aguarde o fim do teste.'
    $status.Text = 'Fechar esta janela cancela o teste.'
    $script:nextLine = $inputPipe.ReadLineAsync()
})
$window.Add_FormClosing({ ClearInvite })
$timer.Start()
$window.Add_Shown({
    if (![Keep.Panel]::IsWindowVisible($window.Handle)) {
        $window.Close()
        return
    }
    $window.TopMost = $true
    $window.Activate()
    $window.TopMost = $false
    [Console]::Error.WriteLine('KEEP_PANEL_VISIBLE')
})
[void]$window.ShowDialog()
$timer.Dispose()
$inputPipe.Dispose()
