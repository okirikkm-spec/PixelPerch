PixelPerch с панелью поверх Win+Tab
НЕОФИЦИАЛЬНАЯ ВЕРСИЯ / UNOFFICIAL VERSION
=========================================

РУССКИЙ

Это изменённая версия PixelPerch. Автор оригинала её не делал, не одобрял и
не поддерживает. Официальная версия: https://github.com/Rover1218/PixelPerch

Установка (64-разрядная Windows 11)
 1. Распакуйте весь архив в папку на этом компьютере.
 2. Откройте Install.cmd двойным щелчком (не от имени администратора).
 3. Прочитайте, что будет сделано. Если согласны, напишите "да".
 4. Windows спросит разрешение администратора. Согласитесь.
 5. Нажмите Win+Tab: панель останется на экране.

Если PixelPerch у вас уже был, ваши настройки останутся. Включите панель, если
она выключена: Настройки PixelPerch, "Панель задач".

Что меняется в Windows
 - PixelPerch ставится в вашу учётную запись и запускается при входе.
 - Dock Lens ставится в C:\Program Files\PixelPerch Dock Lens.
 - В ДОВЕРЕННЫЕ КОРНЕВЫЕ СЕРТИФИКАТЫ компьютера добавляется сертификат
   "PixelPerch Dock Lens Local ...". Windows показывает поверх Win+Tab только
   программы с доверенной подписью. Сертификат создаётся на вашем компьютере,
   подписывает один файл, и ключ сразу удаляется: подписать им что-то ещё
   нельзя, выпускать другие сертификаты он тоже не может.

Файлы не подписаны платным сертификатом, поэтому SmartScreen или антивирус
могут предупредить. Если установка вам не подходит, не продолжайте. Один
PixelPerch без панели поверх Win+Tab: files\PixelPerch-Setup.exe.

Удаление
 Uninstall.cmd, или Параметры Windows, Приложения, Установленные приложения,
 "PixelPerch Dock Lens". Удаляются программа и её сертификат, потом можно
 удалить и сам PixelPerch. Его настройки останутся, если не выбрать иное.


ENGLISH

This is a modified version of PixelPerch. It is not made, endorsed or supported
by the original author. Official: https://github.com/Rover1218/PixelPerch

Install (64-bit Windows 11)
 1. Unpack the whole archive into a folder on this computer.
 2. Open Install.cmd with a double click (not as administrator).
 3. Read what will happen. If you agree, type "yes".
 4. Windows asks for an administrator. Agree.
 5. Press Win+Tab: the dock stays on the screen.

If you already had PixelPerch, your settings stay. Switch the dock on if it is
off: PixelPerch Settings, Taskbar.

What changes in Windows
 - PixelPerch is installed for your account and starts when you sign in.
 - Dock Lens is installed in C:\Program Files\PixelPerch Dock Lens.
 - A certificate, "PixelPerch Dock Lens Local ...", is added to the computer's
   TRUSTED ROOT CERTIFICATES. Windows shows only programs with a trusted
   signature above Win+Tab. The certificate is made on your computer, signs one
   file, and its key is deleted at once: nothing else can be signed with it, and
   it can't issue other certificates.

The files aren't signed with a paid certificate, so SmartScreen or an antivirus
may warn. If you don't want this, don't go on. PixelPerch alone, without the
dock above Win+Tab: files\PixelPerch-Setup.exe.

Uninstall
 Uninstall.cmd, or Windows Settings, Apps, Installed apps, "PixelPerch Dock
 Lens". It removes the program and its certificate, and then offers to remove
 PixelPerch itself. Its settings stay unless you choose otherwise.
