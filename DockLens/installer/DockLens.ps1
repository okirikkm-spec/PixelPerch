# Puts Dock Lens on this PC and takes it away again. Install.ps1 starts the
# administrator's part from memory, after checking it; the copy in Program
# Files is for removing it.
#
#   Install    (administrator) signs Dock Lens with a certificate made here,
#              for this one file, and trusts that certificate on this PC
#   Remove     (administrator) takes the program and the certificate away
#   Uninstall  (the user) explains, asks, and starts Remove
param([string]$Action, [string]$File, [string]$Hash)
$ErrorActionPreference = 'Stop'
# Windows' own modules only: the user's settings must not choose what runs here.
$env:PSModulePath = [Environment]::SystemDirectory + '\WindowsPowerShell\v1.0\Modules'

$Name    = 'PixelPerch Dock Lens'
$Exe     = 'PixelPerchDockLens.exe'
$Subject = 'CN=PixelPerch Dock Lens Local'
$PS      = [Environment]::SystemDirectory + '\WindowsPowerShell\v1.0\powershell.exe'

# Everything on the PC that this touches. The tests use places of their own.
function Get-Places {
    @{
        Dir    = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) $Name
        Record = "HKLM:\SOFTWARE\$Name"
        Apps   = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\$Name"
        Scope  = 'LocalMachine'
        Trust  = 'Root'
        Good   = { param($f) (Get-AuthenticodeSignature -LiteralPath $f).Status -eq 'Valid' }
    }
}

function Say($ru, $en) { Write-Host $(if ((Get-UICulture).TwoLetterISOLanguageName -eq 'ru') { $ru } else { $en }) }

function Stop-With([int]$code, [string]$why) {
    $e = New-Object InvalidOperationException $why
    $e.Data['code'] = $code
    throw $e
}

function Get-Digest([byte[]]$data) {
    $sha = [Security.Cryptography.SHA256]::Create()
    try { [BitConverter]::ToString($sha.ComputeHash($data)).Replace('-', '') } finally { $sha.Dispose() }
}

# Only administrators and Windows itself may change what is there.
function Assert-Protected([string]$path) {
    $item = Get-Item -LiteralPath $path -Force
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { Stop-With 21 "A link, not a real path: $path" }
    $acl = $item.GetAccessControl()
    $sid = [Security.Principal.SecurityIdentifier]
    # SYSTEM, Administrators, TrustedInstaller, and the owner (one of these).
    $ok = 'S-1-5-18', 'S-1-5-32-544', 'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464'
    if ($ok -notcontains $acl.GetOwner($sid).Value) { Stop-With 21 "Owned by somebody else: $path" }
    # Write, append, delete, change permissions, take ownership, and generic write or all.
    $change = 0x2 -bor 0x4 -bor 0x10 -bor 0x40 -bor 0x100 -bor 0x10000 -bor 0x40000 -bor 0x80000 -bor 0x40000000 -bor 0x10000000
    foreach ($r in $acl.GetAccessRules($true, $true, $sid)) {
        if ($r.AccessControlType -eq 'Allow' -and ([int]$r.FileSystemRights -band $change) -and ($ok + 'S-1-3-0') -notcontains $r.IdentityReference.Value) {
            Stop-With 21 "Others may change it: $path"
        }
    }
}

function Set-Owner([string]$path) {
    $item = Get-Item -LiteralPath $path -Force
    $acl = $item.GetAccessControl('Owner')
    $acl.SetOwner((New-Object Security.Principal.SecurityIdentifier 'S-1-5-32-544'))
    $item.SetAccessControl($acl)
}

function Use-Store($places, [string]$store, [scriptblock]$do) {
    $s = New-Object Security.Cryptography.X509Certificates.X509Store($store, $places.Scope)
    $s.Open('ReadWrite')
    try { & $do $s } finally { $s.Close() }
}

# Takes the certificate with this thumbprint out of the trusted ones, if it is
# one of ours.
function Remove-Trust($places, [string]$thumbprint) {
    if ($thumbprint -notmatch '^[0-9A-F]{40}$') { return }
    Use-Store $places $places.Trust {
        param($s)
        foreach ($c in @($s.Certificates | Where-Object { $_.Thumbprint -eq $thumbprint })) {
            if ($c.Subject -eq $Subject -or $c.Subject.StartsWith("$Subject ")) { $s.Remove($c) }
        }
    }
}

function Test-Trust($places, [string]$thumbprint) {
    $script:found = $false
    Use-Store $places $places.Trust { param($s) $script:found = @($s.Certificates | Where-Object { $_.Thumbprint -eq $thumbprint }).Count -gt 0 }
    $script:found
}

function Get-Record($places, [string]$value) {
    if (Test-Path -LiteralPath $places.Record) { [string](Get-Item -LiteralPath $places.Record).GetValue($value, '') } else { '' }
}

function Set-Record($places, [string]$value, [string]$text) {
    if (!(Test-Path -LiteralPath $places.Record)) { $null = New-Item -Path $places.Record -Force }
    $null = New-ItemProperty -LiteralPath $places.Record -Name $value -Value $text -PropertyType String -Force
}

# Signs $path with a key made for this one signature and destroyed right after.
# Returns the public certificate.
function Invoke-SignOnce($places, [string]$path) {
    $my = "Cert:\$($places.Scope)\My"
    $software = [Security.Cryptography.CngProvider]::MicrosoftSoftwareKeyStorageProvider
    $keys = if ($places.Scope -eq 'LocalMachine') { [Security.Cryptography.CngKeyOpenOptions]::MachineKey } else { [Security.Cryptography.CngKeyOpenOptions]::UserKey }
    $cert = $null; $key = $null; $public = $null
    # Not a CA, and good for signing programs only.
    $extensions = '2.5.29.37={critical}{text}1.3.6.1.5.5.7.3.3', '2.5.29.19={critical}{text}ca=false'
    $subjectHere = "$Subject $([Guid]::NewGuid().ToString('N').Substring(0, 12))"
    try {
        $cert = New-SelfSignedCertificate -Type Custom -Subject $subjectHere -KeyUsage DigitalSignature -TextExtension $extensions `
            -KeyAlgorithm RSA -KeyLength 3072 -HashAlgorithm SHA256 -KeyExportPolicy NonExportable -Provider $software.Provider `
            -CertStoreLocation $my -NotAfter (Get-Date).AddYears(10)
        $rsa = [Security.Cryptography.X509Certificates.RSACertificateExtensions]::GetRSAPrivateKey($cert)
        try { $key = $rsa.Key.KeyName } finally { $rsa.Dispose() }
        $public = New-Object Security.Cryptography.X509Certificates.X509Certificate2 (, $cert.RawData)
        $null = Set-AuthenticodeSignature -LiteralPath $path -Certificate $cert -HashAlgorithm SHA256
    } finally {
        if ($cert) {
            Remove-Item -LiteralPath "$my\$($cert.Thumbprint)" -DeleteKey -ErrorAction SilentlyContinue
            if ($key -and [Security.Cryptography.CngKey]::Exists($key, $software, $keys)) {
                [Security.Cryptography.CngKey]::Open($key, $software, $keys).Delete()
            }
            # Windows lays a copy among the intermediate ones.
            Use-Store $places 'CA' { param($s) foreach ($c in @($s.Certificates | Where-Object { $_.Thumbprint -eq $cert.Thumbprint })) { $s.Remove($c) } }
        }
    }
    if (!$key -or [Security.Cryptography.CngKey]::Exists($key, $software, $keys) -or (Test-Path -LiteralPath "$my\$($cert.Thumbprint)")) {
        Stop-With 23 'The signing key could not be deleted'
    }
    $basic = $public.Extensions | Where-Object { $_.Oid.Value -eq '2.5.29.19' }
    if ($public.HasPrivateKey -or !$basic -or $basic.CertificateAuthority) { Stop-With 22 'Not the certificate that was asked for' }
    $by = (Get-AuthenticodeSignature -LiteralPath $path).SignerCertificate
    if (!$by -or $by.Thumbprint -ne $public.Thumbprint) { Stop-With 22 'Signing failed' }
    $public
}

function Stop-Lens([string]$path) {
    foreach ($p in @(Get-Process -Name ([IO.Path]::GetFileNameWithoutExtension($path)) -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $path })) {
        Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
        $null = $p.WaitForExit(5000)
    }
}

# A virus scanner can hold a file for a moment.
function Invoke-Patiently([scriptblock]$do) {
    for ($i = 0; ; $i++) {
        try { return (& $do) } catch { if ($i -ge 20) { throw } else { Start-Sleep -Milliseconds 250 } }
    }
}

# $program: Dock Lens as packaged; $self: this script, for removing it later.
function Install-Lens($places, [byte[]]$program, [string]$self) {
    $dir = $places.Dir
    $target = Join-Path $dir $Exe
    $next = Join-Path $dir 'next.exe'
    $last = Join-Path $dir 'last.exe'
    $script = Join-Path $dir 'DockLens.ps1'
    $newDir = !(Test-Path -LiteralPath $dir)
    $cert = $null; $swapped = $false; $trusted = $false
    $recorded = Get-Record $places 'Certificate'
    # An install that was cut off.
    Remove-Trust $places (Get-Record $places 'Pending')
    try {
        if ($newDir) {
            $null = New-Item -ItemType Directory -Path $dir
            if ($places.Scope -eq 'LocalMachine') { Set-Owner $dir }
        }
        if ($places.Scope -eq 'LocalMachine') { Assert-Protected $dir }
        # Cut off while the files changed places: the old one is the good one.
        if ((Test-Path -LiteralPath $last) -and !(Test-Path -LiteralPath $target)) { [IO.File]::Move($last, $target) }
        foreach ($f in $next, $last) { if (Test-Path -LiteralPath $f) { Remove-Item -LiteralPath $f -Force } }
        $had = Test-Path -LiteralPath $target
        $old = @($recorded)
        if ($had) {
            if ($places.Scope -eq 'LocalMachine') { Assert-Protected $target }
            # Installed before there was a record.
            $by = (Get-AuthenticodeSignature -LiteralPath $target).SignerCertificate
            if ($by) { $old += $by.Thumbprint }
        }

        # From here on the files are where only administrators can change them.
        [IO.File]::WriteAllBytes($next, $program)
        $cert = Invoke-SignOnce $places $next
        Set-Record $places 'Pending' $cert.Thumbprint
        $trusted = $true
        Use-Store $places $places.Trust { param($s) $s.Add($cert) }
        if (!(& $places.Good $next)) { Stop-With 24 'Windows does not accept the signature' }

        Stop-Lens $target
        if ($had) { Invoke-Patiently { [IO.File]::Move($target, $last) } }
        $swapped = $true
        Invoke-Patiently { [IO.File]::Move($next, $target) }
        if (!(& $places.Good $target)) { Stop-With 24 'Windows does not accept the signature' }

        [IO.File]::WriteAllText($script, $self, (New-Object Text.UTF8Encoding $true))
        # Whoever owns a file may change who can write to it.
        if ($places.Scope -eq 'LocalMachine') { foreach ($f in $target, $script) { Set-Owner $f; Assert-Protected $f } }
        $null = New-Item -Path $places.Apps -Force
        $values = @{
            DisplayName = $Name; DisplayIcon = $target; InstallLocation = $dir; Publisher = 'PixelPerch fork'
            UninstallString = "`"$PS`" -NoProfile -ExecutionPolicy Bypass -File `"$script`" -Action Uninstall"
        }
        foreach ($v in $values.Keys) { $null = New-ItemProperty -LiteralPath $places.Apps -Name $v -Value $values[$v] -PropertyType String -Force }
        foreach ($v in 'NoModify', 'NoRepair') { $null = New-ItemProperty -LiteralPath $places.Apps -Name $v -Value 1 -PropertyType DWord -Force }
        Set-Record $places 'Certificate' $cert.Thumbprint
    } catch {
        $problem = $_
        # Everything back as it was; one step failing must not stop the others.
        $undo = {
            if ($swapped) {
                Stop-Lens $target
                if (Test-Path -LiteralPath $last) {
                    if (Test-Path -LiteralPath $target) { Invoke-Patiently { Remove-Item -LiteralPath $target -Force } }
                    Invoke-Patiently { [IO.File]::Move($last, $target) }
                } elseif (!$had -and (Test-Path -LiteralPath $target)) { Invoke-Patiently { Remove-Item -LiteralPath $target -Force } }
            }
        }, {
            if (Test-Path -LiteralPath $next) { Remove-Item -LiteralPath $next -Force }
        }, {
            if ($trusted) { Remove-Trust $places $cert.Thumbprint }
        }, {
            if ($recorded) { Set-Record $places 'Certificate' $recorded }
            if (Test-Path -LiteralPath $places.Record) {
                if (!$trusted -or !(Test-Trust $places $cert.Thumbprint)) { Remove-ItemProperty -LiteralPath $places.Record -Name 'Pending' -ErrorAction SilentlyContinue }
                if (!$recorded -and !(Get-Record $places 'Pending')) { Remove-Item -LiteralPath $places.Record -Recurse -Force }
            }
        }, {
            if (!$recorded) {
                if (Test-Path -LiteralPath $places.Apps) { Remove-Item -LiteralPath $places.Apps -Recurse -Force }
                if (Test-Path -LiteralPath $script) { Remove-Item -LiteralPath $script -Force }
            }
        }, {
            if ($newDir -and (Test-Path -LiteralPath $dir) -and !(Get-ChildItem -LiteralPath $dir -Force)) { [IO.Directory]::Delete($dir, $false) }
        }
        foreach ($u in $undo) { try { . $u } catch { Write-Host "Undo: $($_.Exception.Message)" } }
        throw $problem
    }
    # It works. What is left of the one before can go.
    Remove-ItemProperty -LiteralPath $places.Record -Name 'Pending' -ErrorAction SilentlyContinue
    foreach ($t in $old) { if ($t -and $t -ne $cert.Thumbprint) { Remove-Trust $places $t } }
    if (Test-Path -LiteralPath $last) { try { Invoke-Patiently { Remove-Item -LiteralPath $last -Force } } catch { Write-Host $_.Exception.Message } }
}

function Remove-Lens($places) {
    $target = Join-Path $places.Dir $Exe
    $all = @((Get-Record $places 'Certificate'), (Get-Record $places 'Pending'))
    if (Test-Path -LiteralPath $places.Dir) {
        if ($places.Scope -eq 'LocalMachine') { Assert-Protected $places.Dir }
        if (Test-Path -LiteralPath $target) {
            $by = (Get-AuthenticodeSignature -LiteralPath $target).SignerCertificate
            if ($by) { $all += $by.Thumbprint }
        }
    }
    Stop-Lens $target
    # The certificate first: it matters most.
    foreach ($t in $all) {
        if (!$t) { continue }
        Remove-Trust $places $t
        if (Test-Trust $places $t) { Stop-With 25 'The certificate is still there' }
    }
    foreach ($f in $Exe, 'next.exe', 'last.exe', 'DockLens.ps1') {
        $f = Join-Path $places.Dir $f
        if (Test-Path -LiteralPath $f) { Invoke-Patiently { Remove-Item -LiteralPath $f -Force } }
    }
    if ((Test-Path -LiteralPath $places.Dir) -and !(Get-ChildItem -LiteralPath $places.Dir -Force)) { [IO.Directory]::Delete($places.Dir, $false) }
    foreach ($k in $places.Apps, $places.Record) { if (Test-Path -LiteralPath $k) { Remove-Item -LiteralPath $k -Recurse -Force } }
}

function Confirm-Yes {
    Say 'Напишите "да" и нажмите Enter, чтобы продолжить. Любой другой ответ отменяет.' 'Type "yes" and press Enter to go on. Anything else cancels.'
    $answer = Read-Host
    "$answer".Trim() -in 'да', 'yes'
}

function Invoke-Uninstall {
    Say 'Удаление панели PixelPerch поверх Win+Tab (Dock Lens).' 'Removing the PixelPerch dock over Win+Tab (Dock Lens).'
    Say 'Будут удалены программа Dock Lens и её сертификат из доверенных корневых. Windows попросит права администратора.' 'This removes the Dock Lens program and its certificate from the trusted roots. Windows will ask for an administrator.'
    if (!(Confirm-Yes)) { Say 'Отменено, ничего не изменено.' 'Cancelled, nothing was changed.'; return 3 }
    $self = Join-Path (Get-Places).Dir 'DockLens.ps1'
    try { $admin = Start-Process $PS -Verb RunAs -Wait -PassThru -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$self`" -Action Remove" }
    catch { Say 'Разрешение не дано, ничего не изменено.' 'Not allowed, nothing was changed.'; return 3 }
    if ($admin.ExitCode -ne 0) { Say "Удалить не получилось (код $($admin.ExitCode)). Попробуйте ещё раз." "It could not be removed (code $($admin.ExitCode)). Please try again."; return $admin.ExitCode }
    Say 'Dock Lens и сертификат удалены.' 'Dock Lens and its certificate are gone.'

    $app = [string](Get-ItemProperty -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\PixelPerch' -ErrorAction SilentlyContinue).InstallLocation
    if ($app -and (Test-Path -LiteralPath (Join-Path $app 'pixelperch.exe'))) {
        Say 'Удалить и сам PixelPerch? Откроется его окно; настройки останутся, если не выбрать там иное.' 'Remove PixelPerch itself too? Its own window opens; settings stay unless you choose otherwise there.'
        if (Confirm-Yes) { Start-Process (Join-Path $app 'pixelperch.exe') -ArgumentList '--uninstall' }
    }
    return 0
}

function Invoke-Main {
    try {
        switch ($Action) {
            'Install' {
                # Read once: what is checked is what is installed.
                $program = [IO.File]::ReadAllBytes($File)
                if ((Get-Digest $program) -ne $Hash) { Stop-With 20 'Dock Lens is not the packaged file' }
                Install-Lens (Get-Places) $program $Self
            }
            'Remove' { Remove-Lens (Get-Places) }
            'Uninstall' { return (Invoke-Uninstall) }
            default { return 2 }
        }
        return 0
    } catch {
        Write-Host $_.Exception.Message
        $code = $_.Exception.Data['code']
        if ($code) { return [int]$code } else { return 1 }
    }
}

# Nothing happens when the tests load this file.
if ($MyInvocation.InvocationName -ne '.') {
    $Self = $MyInvocation.MyCommand.ScriptBlock.ToString()
    $code = @(Invoke-Main)[-1]
    if ($Action -eq 'Uninstall') { $null = Read-Host $(if ((Get-UICulture).TwoLetterISOLanguageName -eq 'ru') { 'Enter закрывает окно' } else { 'Press Enter to close' }) }
    exit $code
}
