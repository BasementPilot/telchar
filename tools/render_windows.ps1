# Renders a PDF with the Windows PDF engine (Windows.Data.Pdf), one PNG per
# page at 72 dpi times -Scale. Development tool: a renderer independent of MuPDF.
# Usage: powershell -File tools/render_windows.ps1 <file.pdf> <output-dir> [-Scale 1] [-Password x]
param([Parameter(Mandatory)][string]$Pdf, [Parameter(Mandatory)][string]$Out, [double]$Scale = 1, [string]$Password = '')
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Storage.StorageFile, Windows.Storage, ContentType = WindowsRuntime]
$null = [Windows.Data.Pdf.PdfDocument, Windows.Data.Pdf, ContentType = WindowsRuntime]
$null = [Windows.Storage.Streams.InMemoryRandomAccessStream, Windows.Storage.Streams, ContentType = WindowsRuntime]
$methods = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 }
$asOperation = $methods | Where-Object { $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | Select-Object -First 1
$asAction = $methods | Where-Object { $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncAction' } | Select-Object -First 1
function Wait-Operation($operation, [Type]$type) {
    $task = $asOperation.MakeGenericMethod($type).Invoke($null, @($operation))
    $task.Wait()
    $task.Result
}
$source = (Resolve-Path $Pdf).Path
New-Item -ItemType Directory -Force $Out | Out-Null
$file = Wait-Operation ([Windows.Storage.StorageFile]::GetFileFromPathAsync($source)) ([Windows.Storage.StorageFile])
$document = Wait-Operation ([Windows.Data.Pdf.PdfDocument]::LoadFromFileAsync($file, $Password)) ([Windows.Data.Pdf.PdfDocument])
for ($i = 0; $i -lt $document.PageCount; $i++) {
    $page = $document.GetPage($i)
    $stream = New-Object Windows.Storage.Streams.InMemoryRandomAccessStream
    $options = New-Object Windows.Data.Pdf.PdfPageRenderOptions
    # Page sizes are in device independent pixels of 1/96 inch.
    $options.DestinationWidth = [uint32][math]::Round($page.Size.Width * 0.75 * $Scale)
    $options.DestinationHeight = [uint32][math]::Round($page.Size.Height * 0.75 * $Scale)
    $asAction.Invoke($null, @($page.RenderToStreamAsync($stream, $options))).Wait()
    $reader = [System.IO.WindowsRuntimeStreamExtensions]::AsStreamForRead($stream.GetInputStreamAt(0))
    $target = Join-Path (Resolve-Path $Out).Path ("{0}-p{1}.png" -f [System.IO.Path]::GetFileNameWithoutExtension($source), ($i + 1))
    $png = [System.IO.File]::Create($target)
    $reader.CopyTo($png)
    $png.Close()
    $page.Dispose()
    Write-Output $target
}
