# Windows Explorer menu packaging

This directory contains optional manifest fragments for the Windows 11 modern
File Explorer context menu. A distributor must supply the complete package and
installer. Nothing in this directory writes to the registry or changes a
user's configuration.

## Modern menu

Windows 11 activates these modern menu entries only for a packaged desktop
application with package identity. Deploy them with a signed MSIX or sparse
package that contains a complete `AppxManifest.xml` with the application's
identity, publisher, version and architecture. Sign the package with a
certificate trusted on the target device, then register the package for the
user or device. These templates intentionally contain no identity, publisher,
certificate, signature or signing configuration.

Merge the extension elements from each fragment into the packaged desktop
application's `<Extensions>` element. The root `<Package>` element must
declare the following namespaces and include them in `IgnorableNamespaces`.

```xml
xmlns:com="http://schemas.microsoft.com/appx/manifest/com/windows10"
xmlns:desktop4="http://schemas.microsoft.com/appx/manifest/desktop/windows10/4"
xmlns:desktop5="http://schemas.microsoft.com/appx/manifest/desktop/windows10/5"
```

`taba.exe` and `taba_explorer.dll` must be deployed beside one another in the
package or sparse-package external location. The COM class path in the
fragments is the relative DLL name `taba_explorer.dll`.

| Fragment | Action | CLSID | Directory item |
| --- | --- | --- | --- |
| `action-open.xml` | `open` | `{B749B42A-5E11-44E9-A2C1-E75AA4490D01}` | Yes |
| `action-extract-here.xml` | `extract-here` | `{B749B42A-5E11-44E9-A2C1-E75AA4490D02}` | No |
| `action-extract-named.xml` | `extract-named` | `{B749B42A-5E11-44E9-A2C1-E75AA4490D03}` | No |
| `action-extract.xml` | `extract` | `{B749B42A-5E11-44E9-A2C1-E75AA4490D04}` | No |
| `action-add.xml` | `add` | `{B749B42A-5E11-44E9-A2C1-E75AA4490D05}` | Yes |
| `action-quick-add.xml` | `quick-add` | `{B749B42A-5E11-44E9-A2C1-E75AA4490D06}` | Yes |

Every fragment has a `desktop5:ItemType Type="*"` entry for selected files.
The `open`, `add` and `quick-add` fragments also have a
`desktop5:ItemType Type="Directory"` entry with the same verb ID and CLSID so
those actions are offered for selected folders. The three extraction actions
remain file-only.

## No package identity

Do not deploy these modern XML fragments for a portable or otherwise unpackaged
installation. Without package identity, Windows does not activate the
`desktop4`/`desktop5` modern menu extensions.

Use Taba's classic menu registration instead. The application's integration
command (`taba integration install --menus ...`) maintains per-user classic
entries under `HKCU\Software\Classes`, including the `ExplorerCommandHandler`
CLSIDs and `InprocServer32` paths to `taba_explorer.dll` beside `taba.exe`.
Classic entries appear in the classic context menu, including Windows 11's
“Show more options” menu. They do not provide the modern top-level menu.

The DLL exports `DllGetClassObject` and `DllCanUnloadNow` only. It has no
`DllRegisterServer` or `DllUnregisterServer` export, so `regsvr32` is not a
supported deployment path. The crate and these XML fragments do not install
packages, write registry entries, register file associations or send shell
notifications.
