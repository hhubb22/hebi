# Run the fixture checks, or open a local public book in two interactive windows.
param(
    [string]$EpubRoot = $env:HEBI_EPUB_EXAMPLES,
    [string]$PdfRoot = $env:HEBI_PDF_EXAMPLES,
    [string]$Matrix,
    [string]$Book
)
$ErrorActionPreference = 'Stop'
if ($Matrix) {
    if ($Book) { throw 'Choose either -Matrix or -Book' }
    $Matrix = (Resolve-Path -LiteralPath $Matrix).ProviderPath
} elseif ($Book) {
    $Book = (Resolve-Path -LiteralPath $Book).ProviderPath
} else {
    if ($EpubRoot) { $EpubRoot = (Resolve-Path -LiteralPath $EpubRoot).ProviderPath }
    if ($PdfRoot) { $PdfRoot = (Resolve-Path -LiteralPath $PdfRoot).ProviderPath }
}
Push-Location (Join-Path $PSScriptRoot '../..')
try {
    $dir = New-Item -ItemType Directory -Force target/desktop
    $version = '1.0.4370.26'
    Write-Host "PowerShell $($PSVersionTable.PSVersion) OS $([Environment]::OSVersion.Version) WebView2 SDK $version"
    $pkg = Join-Path $dir 'webview2.zip'
    if (!(Test-Path -LiteralPath $pkg)) {
        Invoke-WebRequest -Uri "https://api.nuget.org/v3-flatcontainer/microsoft.web.webview2/$version/microsoft.web.webview2.$version.nupkg" -OutFile $pkg
    }
    if ((Get-FileHash -LiteralPath $pkg).Hash -ne '1C0DACAC84B70109B3FD42F90C53A0BA942ABC3A87590D7A4E0CCD86E4A06CF4') {
        throw 'WebView2 package checksum mismatch'
    }
    Expand-Archive -LiteralPath $pkg -DestinationPath "$dir\sdk" -Force
    Copy-Item "$dir\sdk/lib/net462/Microsoft.Web.WebView2.Core.dll","$dir\sdk/lib/net462/Microsoft.Web.WebView2.WinForms.dll","$dir\sdk/runtimes/win-x64/native/WebView2Loader.dll" $dir -Force
    rustup run 1.100.1 cargo build --locked --example desktop_probe
    if ($LASTEXITCODE) { throw 'Rust build failed' }
    Copy-Item target/debug/examples/desktop_probe.dll $dir -Force
    & "$env:WINDIR/Microsoft.NET/Framework64/v4.0.30319/csc.exe" /nologo /platform:x64 "/out:$dir\Probe.exe" `
        "/r:$dir\Microsoft.Web.WebView2.Core.dll" "/r:$dir\Microsoft.Web.WebView2.WinForms.dll" `
        /r:System.Web.Extensions.dll /r:System.IO.Compression.dll /r:System.IO.Compression.FileSystem.dll `
        "$PSScriptRoot\Matrix.cs" "$PSScriptRoot\MatrixPdf.cs" "$PSScriptRoot\Native.cs" "$PSScriptRoot\Window.cs" "$PSScriptRoot\Probe.cs"
    if ($LASTEXITCODE) { throw 'Host build failed' }
    Copy-Item examples/web/cfi-map.js $dir -Force
    if ($Matrix) {
        $results = New-Item -ItemType Directory -Path (Join-Path $dir ("matrix-" + [guid]::NewGuid().ToString("N")))
        Write-Host "evidence=$results"
        Copy-Item hosts/matrix.js $dir -Force
        & "$dir\Probe.exe" '--matrix' $Matrix "$results"
        if ($LASTEXITCODE) { throw 'Matrix execution failed' }
        & python -B scripts/native_results.py desktop $Matrix "$results"
    } elseif ($Book) {
        & "$dir\Probe.exe" $Book
    } else {
        if (!$EpubRoot) { $EpubRoot = (Resolve-Path '../hebi-epub-fixtures').ProviderPath }
        if (!$PdfRoot) { $PdfRoot = (Resolve-Path 'knowledge/data_room/raw/pdf/pdf20examples').ProviderPath }
        & "$dir\Probe.exe" $EpubRoot $PdfRoot
    }
    if ($LASTEXITCODE) { throw 'WebView2 check failed' }
} finally {
    Pop-Location
}
