# Tries the installer without changing what this PC trusts: folders in Temp,
# registry keys and a certificate store of its own under the current user.
# The store isn't one that Windows trusts. Needs a built Dock Lens.
$ErrorActionPreference = 'Stop'
$script:failed = 0
function Check([string]$what, [bool]$ok) { if ($ok) { "ok    $what" } else { $script:failed++; "FAIL  $what" } }

foreach ($f in 'DockLens.ps1', 'Install.ps1', 'make-zip.ps1') {
    $errors = $null
    $null = [Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot $f), [ref]$null, [ref]$errors)
    Check "$f parses" (!$errors)
}
. (Join-Path $PSScriptRoot 'DockLens.ps1')
. (Join-Path $PSScriptRoot 'Install.ps1')
Check 'the real places are for the whole PC' ((Get-Places).Scope -eq 'LocalMachine' -and (Get-Places).Trust -eq 'Root')

$id = [Guid]::NewGuid().ToString('N').Substring(0, 8)
$temp = Join-Path ([IO.Path]::GetTempPath()) "Тест d'Arc ’q’ & (1) $id"
$reg = "HKCU:\Software\PixelPerchTest$id"
$storeName = "PixelPerchTest$id"
$places = @{
    Dir = Join-Path $temp 'Dock Lens'; Record = "$reg\Record"; Apps = "$reg\Apps"; Scope = 'CurrentUser'; Trust = $storeName
    Good = { param($f) $s = Get-AuthenticodeSignature -LiteralPath $f; $s.SignerCertificate -and $s.Status -ne 'HashMismatch' -and $s.Status -ne 'NotSigned' }
}
function Trusted { $script:n = 0; Use-Store $places $storeName { param($s) $script:n = $s.Certificates.Count }; $script:n }
function Mine { @(Get-ChildItem Cert:\CurrentUser\My, Cert:\CurrentUser\CA, Cert:\CurrentUser\Root, Cert:\LocalMachine\Root | Where-Object { $_.Subject -like 'CN=PixelPerch Dock Lens Local*' } | ForEach-Object { $_.PSParentPath + $_.Thumbprint } | Sort-Object) -join ';' }
$keyDir = Join-Path $env:APPDATA 'Microsoft\Crypto\Keys'
function Keys { @(Get-ChildItem -LiteralPath $keyDir -Force -ErrorAction SilentlyContinue).Count }
$mine = Mine; $keys = Keys
try {
    $null = New-Item -ItemType Directory -Force $temp
    $program = [IO.File]::ReadAllBytes((Join-Path (Split-Path $PSScriptRoot) 'PixelPerchDockLens.exe'))
    $self = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'DockLens.ps1'))
    $target = Join-Path $places.Dir $Exe

    Install-Lens $places $program $self
    $one = (Get-AuthenticodeSignature -LiteralPath $target).SignerCertificate
    Check 'installed and signed' ([bool]$one)
    Check 'the certificate is recorded and the only one' ((Get-Record $places 'Certificate') -eq $one.Thumbprint -and (Trusted) -eq 1 -and !(Get-Record $places 'Pending'))
    Check 'no signing key or certificate is left' ((Mine) -eq $mine -and (Keys) -eq $keys)
    $basic = $one.Extensions | Where-Object { $_.Oid.Value -eq '2.5.29.19' }
    $use = ($one.Extensions | Where-Object { $_.Oid.Value -eq '2.5.29.37' }).EnhancedKeyUsages
    Check 'not a CA' ($basic -and !$basic.CertificateAuthority -and $basic.Critical)
    Check 'for signing programs only' (@($use).Count -eq 1 -and $use[0].Value -eq '1.3.6.1.5.5.7.3.3')
    $chain = New-Object Security.Cryptography.X509Certificates.X509Chain
    $chain.ChainPolicy.RevocationMode = 'NoCheck'
    $null = $chain.Build($one)
    Check 'all that is missing is trust' ((@($chain.ChainStatus | ForEach-Object { $_.Status }) -join ',') -eq 'UntrustedRoot')
    Check 'only the files that belong there' ((@(Get-ChildItem -LiteralPath $places.Dir | ForEach-Object { $_.Name } | Sort-Object) -join ',') -eq 'DockLens.ps1,PixelPerchDockLens.exe')
    Check 'its copy for removing is the same script' ([IO.File]::ReadAllText((Join-Path $places.Dir 'DockLens.ps1')) -eq $self)

    Install-Lens $places $program $self
    $two = (Get-AuthenticodeSignature -LiteralPath $target).SignerCertificate
    Check 'again: a new certificate, the old one is gone' ($two.Thumbprint -ne $one.Thumbprint -and (Trusted) -eq 1 -and (Test-Trust $places $two.Thumbprint))

    # Trust fails after the files are ready, then after they changed places.
    $before = (Get-FileHash -LiteralPath $target).Hash
    foreach ($at in 1, 2) {
        $script:calls = 0; $script:at = $at
        $bad = $places.Clone(); $bad.Good = { param($f) $script:calls++; $script:calls -lt $script:at }
        $code = 0
        try { Install-Lens $bad $program $self } catch { $code = $_.Exception.Data['code'] }
        Check "update fails at step $at`: the old one is back" ($code -eq 24 -and (Get-FileHash -LiteralPath $target).Hash -eq $before -and (Trusted) -eq 1 -and (Test-Trust $places $two.Thumbprint) -and (Get-Record $places 'Certificate') -eq $two.Thumbprint -and !(Get-Record $places 'Pending') -and @(Get-ChildItem -LiteralPath $places.Dir).Count -eq 2)
    }

    Remove-Lens $places
    Check 'removed: files, certificate and records' (!(Test-Path -LiteralPath $places.Dir) -and (Trusted) -eq 0 -and !(Test-Path $places.Record) -and !(Test-Path $places.Apps))

    foreach ($at in 1, 2) {
        $script:calls = 0; $script:at = $at
        try { Install-Lens $bad $program $self; $code = 0 } catch { $code = $_.Exception.Data['code'] }
        Check "first install fails at step $at`: nothing is left" ($code -eq 24 -and !(Test-Path -LiteralPath $places.Dir) -and (Trusted) -eq 0 -and !(Test-Path $places.Record) -and !(Test-Path $places.Apps))
    }

    # Somebody else's certificate is never taken away.
    $other = New-SelfSignedCertificate -Type Custom -Subject "CN=Other $id" -CertStoreLocation Cert:\CurrentUser\My
    try {
        $public = New-Object Security.Cryptography.X509Certificates.X509Certificate2 (, $other.RawData)
        Use-Store $places $storeName { param($s) $s.Add($public) }
        Remove-Trust $places $other.Thumbprint
        Check 'other certificates stay' (Test-Trust $places $other.Thumbprint)
    } finally {
        Remove-Item -LiteralPath "Cert:\CurrentUser\My\$($other.Thumbprint)" -DeleteKey
        Remove-Item -LiteralPath "Cert:\CurrentUser\CA\$($other.Thumbprint)" -ErrorAction SilentlyContinue
    }

    $code = 0
    try { Assert-Protected $temp } catch { $code = $_.Exception.Data['code'] }
    Check 'a folder others can change is refused' ($code -eq 21)
    $ok = $true
    try { Assert-Protected ([Environment]::GetFolderPath('ProgramFiles') + '\Windows Defender') } catch { $ok = $false; $_.Exception.Message }
    Check 'a folder in Program Files is accepted' $ok

    # The administrator's part, started the same way but without rights: with
    # a wrong hash it must stop before it does anything.
    $box = Join-Path $temp 'box'
    $null = New-Item -ItemType Directory $box
    $script1 = Join-Path $box 'DockLens.ps1'
    $lens1 = Join-Path $box $Exe
    [IO.File]::WriteAllText($script1, $self, (New-Object Text.UTF8Encoding $true))
    [IO.File]::WriteAllBytes($lens1, $program)
    $zero = '0' * 64
    $run = { param($sh, $lh) (Start-Process $PS -Wait -PassThru -WindowStyle Hidden -ArgumentList "-NoProfile -ExecutionPolicy Bypass -EncodedCommand $(Get-Bootstrap $script1 $sh $lens1 $lh)").ExitCode }
    Check 'a changed script does not run' ((& $run $zero $zero) -eq 20)
    Check 'a changed Dock Lens is not installed' ((& $run (Get-FileHash -LiteralPath $script1).Hash $zero) -eq 20)

    # Install.ps1 as packed: refused by a changed file, and by the answer.
    [IO.File]::WriteAllText((Join-Path $box 'PixelPerch-Setup.exe'), 'not a program')
    $text = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'Install.ps1'))
    foreach ($p in @(@('@SETUP@', 'PixelPerch-Setup.exe'), @('@LENS@', $Exe), @('@SCRIPT@', 'DockLens.ps1'))) { $text = $text.Replace($p[0], (Get-FileHash -LiteralPath (Join-Path $box $p[1])).Hash) }
    $install = Join-Path $box 'Install.ps1'
    [IO.File]::WriteAllText($install, $text, (New-Object Text.UTF8Encoding $true))
    $in = Join-Path $temp 'in.txt'
    $ask = { param($words) [IO.File]::WriteAllText($in, "$words`r`n`r`n"); (Start-Process $PS -Wait -PassThru -WindowStyle Hidden -RedirectStandardInput $in -RedirectStandardOutput (Join-Path $temp 'out.txt') -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$install`"").ExitCode }
    Check 'no consent: nothing happens' ((& $ask 'no') -eq 3)
    Check 'an empty answer is no consent' ((& $ask '') -eq 3)
    [IO.File]::AppendAllText($lens1, 'x')
    Check 'a changed file is refused before asking' ((& $ask 'no') -eq 20)

    $app = Join-Path $temp 'Приложение'
    Check 'the dock is switched on where there are no settings' ((Set-FirstConfig $app) -and [IO.File]::ReadAllText("$app\data\config.toml") -match 'enabled = true')
    [IO.File]::WriteAllText("$app\data\config.toml", 'mine')
    Check 'settings that are there stay' (!(Set-FirstConfig $app) -and [IO.File]::ReadAllText("$app\data\config.toml") -eq 'mine')
} finally {
    if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp -Recurse -Force }
    if (Test-Path $reg) { Remove-Item $reg -Recurse -Force }
    Remove-Item "HKCU:\Software\Microsoft\SystemCertificates\$storeName" -Recurse -Force -ErrorAction SilentlyContinue
}
Check 'this PC is as it was' ((Mine) -eq $mine -and (Keys) -eq $keys)
if ($script:failed) { "$script:failed failed"; exit 1 } else { 'all passed' }
