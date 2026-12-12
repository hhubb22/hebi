# Rebuild the x64 Rust adapter and run the hidden WebView2 host.
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '../..')
try {
    $dir = New-Item -ItemType Directory -Force target/desktop
    $version = '1.0.4370.26'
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
    & "$env:WINDIR/Microsoft.NET/Framework64/v4.0.30319/csc.exe" /nologo /platform:x64 "/out:$dir\Probe.exe" "/r:$dir\Microsoft.Web.WebView2.Core.dll" "/r:$dir\Microsoft.Web.WebView2.WinForms.dll" "$PSScriptRoot\Probe.cs"
    if ($LASTEXITCODE) { throw 'Host build failed' }
    Copy-Item "$PSScriptRoot\chapter.html" $dir -Force
    & "$dir\Probe.exe"
    if ($LASTEXITCODE) { throw 'WebView2 check failed' }
} finally {
    Pop-Location
}
