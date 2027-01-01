# Sets PixelPerch up for this user, and Dock Lens, which shows its dock above
# Win+Tab, for this PC. Started by Install.cmd or Setup.cpp; see README.txt.
$ErrorActionPreference = 'Stop'
$env:PSModulePath = [Environment]::SystemDirectory + '\WindowsPowerShell\v1.0\Modules'
$PS = [Environment]::SystemDirectory + '\WindowsPowerShell\v1.0\powershell.exe'
# SHA256 of the files beside this one, written here by make-zip.ps1.
$Hashes = @{
    'PixelPerch-Setup.exe'   = '@SETUP@'
    'PixelPerchDockLens.exe' = '@LENS@'
    'DockLens.ps1'           = '@SCRIPT@'
}

function Say($ru, $en) { Write-Host $(if ((Get-UICulture).TwoLetterISOLanguageName -eq 'ru') { $ru } else { $en }) }

function Test-Files([string]$dir) {
    foreach ($f in $Hashes.Keys) {
        $path = Join-Path $dir $f
        if (!(Test-Path -LiteralPath $path -PathType Leaf)) {
            Say "Нет файла $f. Сначала распакуйте весь архив, потом откройте Install.cmd." "$f is missing. Unpack the whole archive first, then open Install.cmd."
            return $false
        }
        if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $Hashes[$f]) {
            Say "Файл $f изменён или повреждён. Скачайте архив заново." "$f was changed or is damaged. Download the archive again."
            return $false
        }
    }
    $true
}

# Started as another account's administrator, PixelPerch would end up there.
function Test-User {
    $me = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $session = (Get-Process -Id $PID).SessionId
    $shell = Get-CimInstance Win32_Process -Filter "Name='explorer.exe' AND SessionId=$session" | Select-Object -First 1
    if (!$shell) { return $true }
    $owner = (Invoke-CimMethod -InputObject $shell -MethodName GetOwnerSid).Sid
    !$owner -or $owner -eq $me
}

# What the administrator's PowerShell runs: it reads the script once, checks
# it, and runs what it checked from memory. Paths go in as base64, so no
# character in them can mean anything.
function Get-Bootstrap([string]$script, [string]$scriptHash, [string]$lens, [string]$lensHash) {
    $b64 = { param($t) [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($t)) }
    foreach ($h in $scriptHash, $lensHash) { if ($h -notmatch '^[0-9A-Fa-f]{64}$') { throw 'Not a SHA256' } }
    $text = @'
$ErrorActionPreference='Stop'
$env:PSModulePath=[Environment]::SystemDirectory+'\WindowsPowerShell\v1.0\Modules'
try {
$u=New-Object Text.UTF8Encoding $false
$b=[IO.File]::ReadAllBytes($u.GetString([Convert]::FromBase64String('{0}')))
$s=[Security.Cryptography.SHA256]::Create()
if([BitConverter]::ToString($s.ComputeHash($b)).Replace('-','') -ne '{1}'){exit 20}
$t=$u.GetString($b).TrimStart([char]0xFEFF)
& ([ScriptBlock]::Create($t)) -Action Install -File $u.GetString([Convert]::FromBase64String('{2}')) -Hash '{3}'
} catch { Write-Host $_.Exception.Message; exit 1 }
'@
    $text = $text.Replace('{0}', (& $b64 $script)).Replace('{1}', $scriptHash).Replace('{2}', (& $b64 $lens)).Replace('{3}', $lensHash)
    [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($text))
}

function Get-AppDir {
    $known = [string](Get-ItemProperty -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\PixelPerch' -ErrorAction SilentlyContinue).InstallLocation
    if ($known -match '^[A-Za-z]:\\.' -and (Test-Path -LiteralPath (Join-Path $known 'pixelperch.exe'))) { return $known.TrimEnd('\') }
    Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Programs\PixelPerch'
}

# The dock is off in a new PixelPerch. Only where there are no settings yet.
function Set-FirstConfig([string]$dir) {
    $config = Join-Path $dir 'data\config.toml'
    if ((Test-Path -LiteralPath $config) -or (Test-Path -LiteralPath (Join-Path $dir 'pixelperch.exe'))) { return $false }
    $null = New-Item -ItemType Directory -Force -Path (Split-Path $config)
    [IO.File]::WriteAllText($config, "[taskbar]`r`nenabled = true`r`n")
    $true
}

function Invoke-Install([string]$here) {
    if ([Environment]::OSVersion.Version.Build -lt 22000 -or ![Environment]::Is64BitProcess) {
        Say 'Нужна 64-разрядная Windows 11.' 'This needs 64-bit Windows 11.'; return 2
    }
    if (!(Test-Files $here)) { return 20 }
    if (!(Test-User)) {
        Say 'Откройте установщик обычным двойным щелчком, не от имени другого администратора.' 'Open the installer with a normal double click, not as another administrator.'; return 2
    }
    Say @'

PixelPerch с панелью поверх Win+Tab

НЕОФИЦИАЛЬНАЯ изменённая версия. Автор оригинала её не делал, не одобрял и не
поддерживает. Официальная: https://github.com/Rover1218/PixelPerch

Что будет сделано:
 1. PixelPerch установится для вашей учётной записи и будет запускаться при
    входе в Windows. Если его ещё не было, его панель заменит панель задач
    (вернуть обычную можно в настройках).
 2. Программа Dock Lens установится в Program Files. Она показывает панель
    поверх Win+Tab.

ВАЖНО. Для второго пункта нужны права администратора, и установщик ДОБАВИТ
СЕРТИФИКАТ В ДОВЕРЕННЫЕ КОРНЕВЫЕ этого компьютера. Без этого Windows не
разрешает обычным программам показываться поверх Win+Tab. Сертификат создаётся
здесь, им подписывается один файл, после чего ключ сразу удаляется, так что
подписать им что-то ещё будет нельзя.

Файлы не подписаны платным сертификатом: Windows или антивирус могут
предупредить. Удалить всё: Параметры Windows, "Установленные
приложения", PixelPerch Dock Lens.
'@ @'

PixelPerch with its dock above Win+Tab

An UNOFFICIAL modified version, not made, endorsed or supported by the
original author. The official one: https://github.com/Rover1218/PixelPerch

What will happen:
 1. PixelPerch is installed for your account and starts when you sign in. If
    you didn't have it, its dock takes the taskbar's place (Settings brings
    Windows' own back).
 2. The program Dock Lens is installed in Program Files. It shows the dock
    above Win+Tab.

IMPORTANT. The second step needs an administrator, and ADDS A CERTIFICATE TO
THIS COMPUTER'S TRUSTED ROOTS. Without that, Windows doesn't let ordinary
programs show above Win+Tab. The certificate is made here and signs one file;
its key is then deleted at once, so nothing else can be signed with it.

The files aren't signed with a paid certificate: Windows or an antivirus may
warn. To remove everything: Windows Settings, "Installed apps", PixelPerch
Dock Lens.
'@
    Say 'Если согласны, напишите "да" и нажмите Enter. Любой другой ответ отменяет установку.' 'If you agree, type "yes" and press Enter. Anything else cancels.'
    $answer = Read-Host
    if ("$answer".Trim() -notin 'да', 'yes') { Say 'Отменено, ничего не изменено.' 'Cancelled, nothing was changed.'; return 3 }

    $lensDir = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'PixelPerch Dock Lens'
    $hadLens = Test-Path -LiteralPath (Join-Path $lensDir 'PixelPerchDockLens.exe')
    Say 'Сейчас Windows спросит разрешение администратора...' 'Windows will now ask for an administrator...'
    $code = Get-Bootstrap (Join-Path $here 'DockLens.ps1') $Hashes['DockLens.ps1'] (Join-Path $here 'PixelPerchDockLens.exe') $Hashes['PixelPerchDockLens.exe']
    try { $admin = Start-Process $PS -Verb RunAs -Wait -PassThru -ArgumentList "-NoProfile -ExecutionPolicy Bypass -EncodedCommand $code" }
    catch { Say 'Разрешение не дано, ничего не изменено.' 'Not allowed, nothing was changed.'; return 3 }
    if ($admin.ExitCode -ne 0) {
        Say "Dock Lens не установлен (код $($admin.ExitCode)), изменения отменены. Если папка на сетевом диске, скопируйте её на этот компьютер и повторите." "Dock Lens was not installed (code $($admin.ExitCode)); its changes were undone. If this folder is on a network drive, copy it to this PC and try again."
        return $admin.ExitCode
    }
    Say 'Dock Lens установлен.' 'Dock Lens is installed.'

    $dir = Get-AppDir
    $first = $false; $problem = $null
    try {
        $first = Set-FirstConfig $dir
        $setup = Start-Process (Join-Path $here 'PixelPerch-Setup.exe') -ArgumentList '--install-to', "`"$dir`"" -PassThru
        $null = $setup.Handle
        $setup.WaitForExit()
        if ($setup.ExitCode -ne 0) { $problem = "code $($setup.ExitCode)" }
    } catch { $problem = $_.Exception.Message }
    if ($problem) {
        if ($first) { Remove-Item -LiteralPath (Join-Path $dir 'data\config.toml') -ErrorAction SilentlyContinue }
        Say "PixelPerch не установлен: $problem" "PixelPerch was not installed: $problem"
        if (!$hadLens) {
            Say 'Убираю Dock Lens и сертификат, Windows спросит разрешение ещё раз...' 'Taking Dock Lens and the certificate away again; Windows will ask once more...'
            $undone = $false
            try {
                $undo = Start-Process $PS -Verb RunAs -Wait -PassThru -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$(Join-Path $lensDir 'DockLens.ps1')`" -Action Remove"
                $undone = $undo.ExitCode -eq 0
            } catch { }
            if (!$undone) { Say 'Dock Lens и сертификат ещё на месте: удалите их в "Установленных приложениях": PixelPerch Dock Lens.' 'Dock Lens and its certificate are still there: remove them in "Installed apps": PixelPerch Dock Lens.' }
        }
        return 4
    }
    $running = $false
    for ($i = 0; $i -lt 30 -and !$running; $i++) { Start-Sleep -Milliseconds 500; $running = [bool](Get-Process PixelPerchDockLens -ErrorAction SilentlyContinue) }
    if ($running) { Say 'Готово. Нажмите Win+Tab: панель останется на экране.' 'Done. Press Win+Tab: the dock stays on the screen.' }
    else { Say 'Установлено. Чтобы панель была поверх Win+Tab, включите её: Настройки PixelPerch, "Панель задач".' 'Installed. For the dock above Win+Tab, switch it on: PixelPerch Settings, Taskbar.' }
    return 0
}

# Nothing happens when the tests load this file.
if ($MyInvocation.InvocationName -ne '.') {
    try { $code = @(Invoke-Install $PSScriptRoot)[-1] } catch { Write-Host $_.Exception.Message; $code = 1 }
    $null = Read-Host $(if ((Get-UICulture).TwoLetterISOLanguageName -eq 'ru') { 'Enter закрывает окно' } else { 'Press Enter to close' })
    exit $code
}
