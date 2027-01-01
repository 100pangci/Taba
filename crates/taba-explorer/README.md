# taba-explorer

`taba-explorer` is the Windows native Explorer command DLL, built as
`taba_explorer.dll`. It implements six fixed `IExplorerCommand` COM classes and
forwards selected local disk paths to the `taba.exe` beside the DLL. It does not
extract or create archives itself.

| Action | CLI key | CLSID |
| --- | --- | --- |
| Open | `open` | `{B749B42A-5E11-44E9-A2C1-E75AA4490D01}` |
| Extract here | `extract-here` | `{B749B42A-5E11-44E9-A2C1-E75AA4490D02}` |
| Extract named | `extract-named` | `{B749B42A-5E11-44E9-A2C1-E75AA4490D03}` |
| Extract | `extract` | `{B749B42A-5E11-44E9-A2C1-E75AA4490D04}` |
| Add | `add` | `{B749B42A-5E11-44E9-A2C1-E75AA4490D05}` |
| Quick add | `quick-add` | `{B749B42A-5E11-44E9-A2C1-E75AA4490D06}` |

## Transfer protocol

The DLL starts the absolute `taba.exe` path beside itself using the following
fixed arguments.

```text
--gui --action ACTION --paths-stdin
```

It never builds a shell command and never puts selected paths in `argv`.
Standard output and standard error are discarded, and the process is created
without a console window. The receiver must consume standard input through EOF
before acting on the request.

Standard input contains one binary `TABAPTH1` message with the following fields.

| Field | Encoding |
| --- | --- |
| Magic | 8 ASCII bytes, `TABAPTH1` |
| Item count | little-endian `u32` |
| Repeated once per item | little-endian `u32` UTF-8 byte length, then that many UTF-8 path bytes |

There is no padding or terminator. A request contains 1 to 100,000 paths. Each
path is at most 1 MiB of UTF-8 and the complete message is at most 16 MiB.
`protocol::encode_paths` and `protocol::decode_paths` implement this framing.
The decoder rejects malformed, truncated, empty, oversized or trailing data,
including invalid UTF-8.

`protocol::validate_path` and `protocol::path_from_utf16` enforce the path
contract. Accepted paths are absolute local drive-rooted paths such as
`C:\folder\archive.zip` and their extended form `\\?\C:\folder\archive.zip`.
Relative paths, UNC and device paths, shell namespace items, forward slashes,
colon streams, wildcard characters, control characters, `.` and `..` segments,
repeated separators, and segments ending in a space or period are rejected.
A final backslash is accepted for a drive root or directory. Non-ASCII names,
including names with characters outside the BMP, are preserved as UTF-8.

## Launch and completion

`IExplorerCommand::Invoke` collects paths from the shell item array, validates
and encodes the entire list, spawns the adjacent regular file `taba.exe`, and
writes the encoded message on the calling thread. The writer loops over short
writes, retries interrupted writes, reports zero-progress writes, calls flush
and closes standard input before returning. `Invoke` returns `S_OK` only after
the complete message was accepted by the pipe and standard input was closed. A
spawn, missing-stdin or write/flush failure returns an error HRESULT (`E_FAIL`).

`Invoke` does not wait for `taba.exe` or its GUI to exit. The child process
handle is dropped after the transfer; dropping it neither waits for nor
terminates the GUI. There is no detached writer thread, so no DLL code remains
executing after the COM call returns and `DllCanUnloadNow` can report unload
safe once all COM objects and server locks are released.

The transfer has several limits.

- Success means the operating system accepted the complete frame and the
  write end of standard input was closed. The receiver sees EOF when it
  consumes the stream. There is no application-level acknowledgement. A
  receiver can still reject the request or fail after the write completes, and
  `Invoke` has already returned `S_OK` in that case.
- A receiver that does not promptly drain standard input can delay `Invoke`
  through pipe backpressure. The GUI must not wait for its own exit or for a
  user decision before reading standard input.
- A broken pipe before all bytes are written is reported by `Invoke`; the
  receiver sees only a partial stream and must reject it. The DLL does not
  retry or restart the receiver.
- The receiver must reject partial messages, bad framing and trailing bytes.
  The DLL cannot guarantee what an unrelated or incompatible `taba.exe` does
  with the stream.

## COM behavior and titles

The DLL exports only `DllGetClassObject` and `DllCanUnloadNow`. Each fixed
CLSID creates a native `IClassFactory`; `CreateInstance` returns the matching
`IExplorerCommand`. Object and `LockServer` counts are tracked atomically, and
`DllCanUnloadNow` returns `S_FALSE` while any factory, command or server lock is
alive.

`GetTitle` reads the current Windows UI language with
`GetUserDefaultUILanguage` for each call. The DLL carries its own four-language
title table so it does not depend on the shared application catalogs.

| Action | English | Simplified Chinese | Traditional Chinese | Japanese |
| --- | --- | --- | --- | --- |
| Open | Open with Taba | 用 Taba 打开 | 使用 Taba 開啟 | Taba で開く |
| Extract here | Extract here | 解压到当前位置 | 解壓縮至目前位置 | ここに展開 |
| Extract named | Extract to named folder | 解压到同名文件夹 | 解壓縮至同名資料夾 | 同名フォルダーに展開 |
| Extract | Extract files… | 解压文件… | 解壓縮檔案… | ファイルを展開… |
| Add | Add to archive… | 添加到压缩包… | 加入壓縮檔… | 圧縮ファイルに追加… |
| Quick add | Quick add | 快速压缩 | 快速壓縮 | クイック圧縮 |

Simplified Chinese IDs `0x0004`, `0x0804` and `0x1004` select the simplified
column. Traditional Chinese IDs `0x0404`, `0x0C04`, `0x1404` and `0x7C04`
select the traditional column. Japanese IDs `0x0011` and `0x0411` select the
Japanese column. English and every other UI language fall back to English.
`Action::title_for_language(language_id)` exposes the same pure mapping for
integration checks.

`GetState` always reports `ECS_ENABLED`, `GetFlags` returns `ECF_DEFAULT`, and
`GetCanonicalName` returns the fixed CLSID for the action. Icons, tooltips and
subcommands are not implemented and return `E_NOTIMPL`. The DLL does not write
the registry, register file associations, launch archive operations itself,
send notifications or perform power actions.

## Deployment and receiver integration

`../../packaging/windows/` contains one modern File Explorer manifest fragment
per action. Deploy those fragments in a signed and registered MSIX or sparse
package that supplies Windows 11 package identity, with `taba.exe` and
`taba_explorer.dll` beside one another. Only `open`, `add` and `quick-add`
declare directory items in addition to file items.

Without package identity, use the classic menu registration supplied by the
application's integration command (`taba integration install --menus ...`).
It writes per-user classic `ExplorerCommandHandler` entries and points their
`InprocServer32` at this DLL. Classic entries appear under the classic context
menu, including Windows 11's “Show more options”. Neither the crate nor the
manifest fragments install packages or change
user configuration. See `../../packaging/windows/README.md` for the complete
deployment notes.

The receiving `taba.exe` must implement `--gui --action ACTION --paths-stdin`
and read the complete protocol message from non-terminal standard input before
continuing. The shared desktop argument parser and integration receiver are
maintained outside this crate; this crate needs no additional public API from
them beyond that command contract. The localized titles above are local to the
DLL because they are needed inside the Explorer COM process.

## Tests

The module uses the following checks.

```text
cargo clippy --locked --offline --target x86_64-pc-windows-msvc -p taba-explorer --all-targets -- -D warnings
cargo test --locked -p taba-explorer
```

The platform-independent tests cover action keys and CLSIDs, four-language
title mapping, the six XML fragments and their directory entries, protocol
round trips, limits, validation, short and interrupted writes, zero-progress
writes, broken pipes and closure of the owned stream.

On Windows, the native COM tests call the real `DllGetClassObject` and
`DllCanUnloadNow` exports for all six actions. They check `IClassFactory`
creation, `IExplorerCommand` identity, title, state, flags, unsupported
methods, aggregation rejection, server locks, object lifetime, unknown
interfaces and null arguments. They never call `Invoke`, never start
`taba.exe` or Explorer, and never read or write registry configuration. The
Windows-only tests must run on a Windows host to execute at runtime; the
Windows clippy target type-checks them on other hosts.
