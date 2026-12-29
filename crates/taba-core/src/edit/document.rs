//! An association is a hint, never a command line. Only known document
//! handlers are selected automatically. Pass one absolute pathname as data.
use super::*;
use std::{
    fs::File,
    process::{Command, Stdio},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Document {
    Text,
    Pdf,
    Png,
    Jpeg,
}

fn refused() -> Error {
    Error::msg(Code::Unsupported, "edit.unsafe")
}
fn unknown() -> Error {
    Error::msg(Code::Unsupported, "edit.handler")
}

pub fn candidate(name: &str) -> bool {
    Document::hint(name).is_some()
}
impl Document {
    fn hint(name: &str) -> Option<Self> {
        let leaf = leaf(name).to_lowercase();
        if leaf.chars().any(|ch| {
            ch.is_control() || matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        }) || leaf.split('.').any(|part| {
            matches!(
                part,
                "exe"
                    | "com"
                    | "msi"
                    | "bat"
                    | "cmd"
                    | "vbs"
                    | "scr"
                    | "ps1"
                    | "sh"
                    | "py"
                    | "js"
                    | "lnk"
                    | "url"
                    | "desktop"
                    | "appimage"
            )
        }) {
            return None;
        }
        match leaf.rsplit_once('.')?.1 {
            "txt" | "log" | "md" | "rst" | "csv" | "tsv" | "json" | "toml" | "ini" | "cfg"
            | "yml" | "yaml" | "srt" => Some(Self::Text),
            "pdf" => Some(Self::Pdf),
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            _ => None,
        }
    }
    pub(super) fn check(name: &str, file: File) -> Result<Self> {
        let kind = Self::hint(name).ok_or_else(refused)?;
        let mut bytes = Vec::new();
        file.take(65536).read_to_end(&mut bytes)?;
        let valid = match kind {
            Self::Text => {
                let cleaned = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
                let safe_text = match std::str::from_utf8(cleaned) {
                    Ok(s) => s,
                    Err(e) if bytes.len() == 65536 && e.error_len().is_none() => {
                        std::str::from_utf8(&cleaned[..e.valid_up_to()]).map_err(|_| refused())?
                    }
                    Err(_) => return Err(refused()),
                };
                let start = safe_text.trim_start().to_ascii_lowercase();
                !bytes.contains(&0)
                    && !bytes.starts_with(b"MZ")
                    && Format::detect(&bytes).is_none()
                    && ![
                        "#!",
                        "@echo",
                        "echo off",
                        "[desktop entry]",
                        "[internetshortcut]",
                        "<script",
                        "<html",
                        "<!doctype",
                        "<?php",
                        "powershell ",
                    ]
                    .iter()
                    .any(|p| start.starts_with(p))
                    && !start.contains("\n[desktop entry]")
                    && !safe_text.contains('\u{1b}')
            }
            Self::Pdf => bytes.starts_with(b"%PDF-"),
            Self::Png => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            Self::Jpeg => bytes.starts_with(b"\xff\xd8\xff"),
        };
        if valid { Ok(kind) } else { Err(refused()) }
    }
    #[cfg(target_os = "linux")]
    fn mime(self, name: &Path) -> &'static str {
        match self {
            Self::Text => match name
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str()
            {
                "md" => "text/markdown",
                "json" => "application/json",
                "csv" => "text/csv",
                "yaml" | "yml" => "application/yaml",
                _ => "text/plain",
            },
            Self::Pdf => "application/pdf",
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Editor {
    Default,
    Desktop(PathBuf),
    Terminal(PathBuf),
}

#[derive(Debug)]
pub struct Launch {
    program: PathBuf,
    path: PathBuf,
    expected: Stamp,
    terminal: bool,
}
impl Launch {
    pub fn prepare(path: &Path, editor: &Editor, c: &Control) -> Result<Self> {
        c.check()?;
        let path = normal(path)?;
        let expected = stamp(&path)?;
        let file = open_snapshot(&path, &expected)?;
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            if file.metadata()?.permissions().mode() & 0o111 != 0 {
                return Err(refused());
            }
        }
        let kind = Document::check(path.to_str().ok_or_else(refused)?, file)?;
        let terminal = matches!(editor, Editor::Terminal(_));
        if terminal && kind != Document::Text {
            return Err(refused());
        }
        let program = match editor {
            Editor::Default => default_program(&path, kind, c)?,
            Editor::Desktop(p) | Editor::Terminal(p) => explicit_program(p, terminal, kind)?,
        };
        if !program.is_absolute() || !program.is_file() || program == path {
            return Err(unknown());
        }
        c.check()?;
        Ok(Self {
            program,
            path,
            expected,
            terminal,
        })
    }
    pub fn terminal(&self) -> bool {
        self.terminal
    }
    fn command(&self) -> Result<Command> {
        if stamp(&self.path)? != self.expected {
            return Err(changed());
        }
        let mut cmd = Command::new(&self.program);
        let app = self
            .program
            .file_stem()
            .and_then(|p| p.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        match app.as_str() {
            "vim" | "vi" | "nvim" => {
                cmd.args([
                    "-u",
                    "NONE",
                    "-i",
                    "NONE",
                    "-n",
                    "--cmd",
                    "set nomodeline",
                    "--",
                ]);
            }
            "nano" => {
                cmd.args(["-I", "--"]);
            }
            _ => (),
        }
        // Avoid archive-driven cwd, PATH lookup and editor startup files
        // adjacent to an untrusted document.
        cmd.current_dir(self.program.parent().ok_or_else(unknown)?)
            .env_remove("VIMINIT")
            .env_remove("EXINIT")
            .arg(&self.path);
        Ok(cmd)
    }
    pub fn desktop(self) -> Result<()> {
        if self.terminal {
            return Err(unknown());
        }
        let mut cmd = self.command()?;
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = cmd.spawn().map_err(|_| unknown())?;
        // A successful launcher may hand the document to an existing process.
        // Its exit is never an edit or cleanup signal.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
    /// Call only after the TUI has ceded input and restored cooked mode.
    pub fn run_terminal(self) -> Result<()> {
        if !self.terminal {
            return Err(unknown());
        }
        let status = self.command()?.status().map_err(|_| unknown())?;
        if !status.success() {
            return Err(Error::msg(Code::Io, "edit.editor_exit"));
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn explicit_program(p: &Path, terminal: bool, kind: Document) -> Result<PathBuf> {
    let name = p.file_name().and_then(|s| s.to_str()).ok_or_else(unknown)?;
    let supported = if terminal {
        matches!(name, "vim" | "vi" | "nvim" | "nano")
    } else {
        match kind {
            Document::Text => matches!(
                name,
                "kwrite" | "kate" | "gedit" | "gnome-text-editor" | "mousepad" | "xed"
            ),
            Document::Pdf => matches!(name, "okular" | "evince" | "papers"),
            Document::Png | Document::Jpeg => matches!(name, "gwenview" | "loupe" | "eog"),
        }
    };
    let canonical = Path::new("/usr/bin").join(name);
    if !supported || !(p == Path::new(name) || p == canonical || p == Path::new("/bin").join(name))
    {
        return Err(unknown());
    }
    Ok(canonical)
}

#[cfg(target_os = "linux")]
fn default_program(path: &Path, kind: Document, c: &Control) -> Result<PathBuf> {
    use std::time::{Duration, Instant};
    if ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .all(|k| env::var_os(k).is_none_or(|v| v.is_empty()))
    {
        return Err(unknown());
    }
    let mut query = Command::new("/usr/bin/gio")
        .args(["mime", kind.mime(path)])
        .env("LC_ALL", "C")
        .current_dir("/")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| unknown())?;
    let start = Instant::now();
    let status = loop {
        let check = c.check();
        if check.is_err() || start.elapsed() > Duration::from_secs(3) {
            let _ = query.kill();
            let _ = query.wait();
            check?;
            return Err(unknown());
        }
        if let Some(status) = query.try_wait()? {
            break status;
        }
        std::thread::sleep(Duration::from_millis(12));
    };
    if !status.success() {
        return Err(unknown());
    }
    let mut result = String::new();
    query
        .stdout
        .take()
        .ok_or_else(unknown)?
        .take(4096)
        .read_to_string(&mut result)?;
    let id = result
        .lines()
        .next()
        .and_then(|s| s.rsplit_once(": "))
        .map(|(_, id)| id)
        .ok_or_else(unknown)?;
    let app = match id {
        "org.kde.kwrite.desktop" => "kwrite",
        "org.kde.kate.desktop" => "kate",
        "org.gnome.TextEditor.desktop" => "gnome-text-editor",
        "org.gnome.gedit.desktop" => "gedit",
        "org.xfce.mousepad.desktop" | "mousepad.desktop" => "mousepad",
        "xed.desktop" => "xed",
        "org.kde.okular.desktop" | "okularApplication_pdf.desktop" => "okular",
        "org.gnome.Evince.desktop" => "evince",
        "org.gnome.Papers.desktop" => "papers",
        "org.kde.gwenview.desktop" => "gwenview",
        "org.gnome.Loupe.desktop" => "loupe",
        "org.gnome.eog.desktop" => "eog",
        _ => return Err(unknown()),
    };
    explicit_program(Path::new(app), false, kind)
}

#[cfg(windows)]
fn explicit_program(p: &Path, terminal: bool, kind: Document) -> Result<PathBuf> {
    let name = p
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(unknown)?
        .to_ascii_lowercase();
    let supported = if terminal {
        matches!(name.as_str(), "vim.exe" | "nvim.exe" | "nano.exe")
    } else {
        match kind {
            Document::Text => matches!(
                name.as_str(),
                "notepad.exe" | "notepad++.exe" | "code.exe" | "kate.exe"
            ),
            Document::Pdf => matches!(
                name.as_str(),
                "sumatrapdf.exe" | "acrord32.exe" | "acrobat.exe"
            ),
            Document::Jpeg | Document::Png => {
                matches!(name.as_str(), "mspaint.exe" | "i_view64.exe")
            }
        }
    };
    if !supported {
        return Err(unknown());
    }
    if !p.is_absolute() && p == Path::new("notepad.exe") {
        return Ok(
            PathBuf::from(env::var_os("SystemRoot").ok_or_else(unknown)?)
                .join("System32/notepad.exe"),
        );
    }
    let resolved = p.canonicalize().map_err(|_| unknown())?;
    let trusted = ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(env::var_os)
        .filter_map(|p| PathBuf::from(p).canonicalize().ok())
        .any(|root| resolved.starts_with(root));
    if !p.is_absolute() || !trusted {
        return Err(unknown());
    }
    Ok(resolved)
}
#[cfg(windows)]
fn default_program(path: &Path, kind: Document, _c: &Control) -> Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_EXECUTABLE, AssocQueryStringW};
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .ok_or_else(unknown)?;
    let suffix = format!(".{ext}\0").encode_utf16().collect::<Vec<_>>();
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    // SAFETY: suffix is NUL terminated; buf has len writable UTF-16 units.
    let status = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_EXECUTABLE,
            suffix.as_ptr(),
            std::ptr::null(),
            buf.as_mut_ptr(),
            &mut len,
        )
    };
    if status != 0 || len < 2 || len as usize > buf.len() {
        return Err(unknown());
    }
    let path = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len as usize - 1]));
    explicit_program(&path, false, kind)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn default_program(_path: &Path, _kind: Document, _c: &Control) -> Result<PathBuf> {
    Err(unknown())
}
#[cfg(not(any(windows, target_os = "linux")))]
fn explicit_program(_path: &Path, _terminal: bool, _kind: Document) -> Result<PathBuf> {
    Err(unknown())
}
