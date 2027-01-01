# Dock Lens

A small helper for this fork's dock. In Win+Tab and Alt+Tab, Windows covers
ordinary windows; Dock Lens shows a live picture of the dock, its menus and the
tray above them and passes clicks on to PixelPerch. Holding Ctrl and the middle
mouse button enlarges the part of the dock under the pointer.

PixelPerch works without it, only its dock isn't shown above Win+Tab then. The
setup in the [releases](../../../releases) installs both.

## Build

With the Visual Studio 2022 Build Tools (C++) in their usual folder:

```bat
.\build.cmd
.\test.cmd
```

`build.cmd` makes `PixelPerchDockLens.exe`, `test.cmd` runs a short check.

## Installing it

The program asks for `uiAccess`, which is what lets it appear above Win+Tab; an
ordinary topmost window stays below. Windows starts such a program only if it is
signed with a certificate that this PC trusts, and lies in a protected folder
such as `C:\Program Files`.

There is no paid certificate here, so the installer in `installer` makes one on
each PC. After the user has agreed, and as an administrator, it

- checks the SHA256 of what it was given, and works from then on only with what
  it checked, in a folder that only administrators can change,
- makes a certificate that isn't a CA and is good for signing programs only,
  signs Dock Lens with it, and deletes its key at once, also if something fails,
- adds the certificate, without a key, to the PC's trusted roots, and notes
  which one it is,
- puts everything back if a step fails.

Updating replaces the certificate. Removing (`Uninstall.cmd`, or "PixelPerch
Dock Lens" in Installed apps) takes exactly that certificate away again.

`installer\test.ps1` tries all of this in folders and a certificate store of its
own, without changing what the PC trusts. `installer\make-zip.ps1` packs the
archive, and the same as one file: `Setup.cpp` unpacks it into a new temporary
folder, keeps the files from being changed, and runs `Install.ps1`.

Dock Lens passes clicks only to the PixelPerch in the folder where its setup put
it for this user, and ends when PixelPerch does.
