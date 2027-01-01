# Dock Lens

A small helper for this fork's dock. In Win+Tab and Alt+Tab, Windows covers
ordinary windows; Dock Lens shows a live picture of the dock, its menus and the
tray above them and passes clicks on to PixelPerch. Holding Ctrl and the middle
mouse button enlarges the part of the dock under the pointer.

PixelPerch works without it. It is here as source only: there is no ready-made
file in the releases.

## Build

With the Visual Studio 2022 Build Tools (C++) in their usual folder:

```bat
.\build.cmd
.\test.cmd
```

`build.cmd` makes `PixelPerchDockLens.exe`, `test.cmd` runs a short check.

## Running it

The program asks for `uiAccess`, which is what lets it appear above Win+Tab.
Windows starts such a program only if it

- is signed with a certificate that this PC trusts, and
- lies in a protected folder such as `C:\Program Files\PixelPerch Dock Lens`.

Just built, it isn't signed, so Windows refuses to start it. Be careful with
trusting a certificate of your own on the whole PC: whoever has its key can sign
programs that Windows then trusts.

It works only with PixelPerch installed in its usual folder,
`%LOCALAPPDATA%\Programs\PixelPerch`, and ends when PixelPerch does.
