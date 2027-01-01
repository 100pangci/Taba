use super::*;

pub(super) fn render_entries(exe: &Path, selection: &Selection) -> Result<Entries> {
    let executable = desktop_executable(exe)?;
    let shell = shell_executable(exe)?;
    let mut mimes = BTreeSet::new();
    for extension in &selection.extensions {
        if !EXTENSIONS.contains(&extension.as_str()) {
            return Err(changed());
        }
        mimes.extend(
            mime_types(extension)
                .ok_or_else(unavailable)?
                .iter()
                .copied(),
        );
    }
    let mut entries = Entries::new();
    if !mimes.is_empty() {
        let mimes = mimes.into_iter().collect::<Vec<_>>().join(";");
        entries.insert(
            DESKTOP.into(),
            entry(format!(
                "[Desktop Entry]\nType=Application\nName=Taba\nName[zh_CN]=Taba\nName[zh_TW]=Taba\nName[ja]=Taba\nExec={executable} --gui --action open -- %F\nIcon=taba\nTerminal=false\nCategories=Utility;Archiving;\nMimeType={mimes};\n"
            ), 0o644),
        );
    }
    if !selection.actions.is_empty() {
        let actions = Action::ALL
            .into_iter()
            .filter(|action| selection.actions.contains(action))
            .map(|action| action.key())
            .collect::<Vec<_>>()
            .join(";");
        let mut dolphin = format!(
            "[Desktop Entry]\nType=Service\nName=Taba\nName[zh_CN]=Taba\nName[zh_TW]=Taba\nName[ja]=Taba\nMimeType=all/all;\nX-KDE-ServiceTypes=KonqPopupMenu/Plugin\nX-KDE-Protocols=file\nX-KDE-Submenu=Taba\nActions={actions};\n"
        );
        for action in Action::ALL {
            if !selection.actions.contains(&action) {
                continue;
            }
            let [english, simplified, traditional, japanese] = labels(action);
            dolphin.push_str(&format!(
                "\n[Desktop Action {}]\nName={english}\nName[zh_CN]={simplified}\nName[zh_TW]={traditional}\nName[ja]={japanese}\nIcon=taba\nExec={executable} --gui --action {} -- %F\n",
                action.key(), action.key()
            ));
            entries.insert(
                script_id(action).into(),
                entry(
                    format!(
                        "#!/bin/sh\nexec {shell} --gui --action {} --nautilus\n",
                        action.key()
                    ),
                    0o755,
                ),
            );
        }
        entries.insert(DOLPHIN.into(), entry(dolphin, 0o755));
    }
    Ok(entries)
}

fn entry(text: String, kind: u32) -> Entry {
    Entry {
        data: text.into_bytes(),
        kind,
    }
}

pub(super) fn desktop_executable(exe: &Path) -> Result<String> {
    let quoted = quote_desktop(exe)?;
    if validate_path(exe)?.contains('%') {
        executable_file(Path::new("/usr/bin/setsid"))?;
        Ok(format!("/usr/bin/setsid -- {quoted}"))
    } else {
        Ok(quoted)
    }
}

pub(super) fn quote_desktop(exe: &Path) -> Result<String> {
    let text = validate_path(exe)?;
    let mut escaped = String::new();
    for character in text.chars() {
        if matches!(character, '\\' | '"' | '`' | '$') {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    Ok(format!(
        "\"{}\"",
        escaped.replace('\\', "\\\\").replace('%', "%%")
    ))
}

pub(super) fn shell_executable(exe: &Path) -> Result<String> {
    Ok(format!("'{}'", validate_path(exe)?.replace('\'', "'\\''")))
}

fn labels(action: Action) -> [&'static str; 4] {
    match action {
        Action::Open => [
            "Open with Taba",
            "用 Taba 打开",
            "使用 Taba 開啟",
            "Taba で開く",
        ],
        Action::Here => [
            "Extract here",
            "解压到当前位置",
            "解壓縮至目前位置",
            "ここに展開",
        ],
        Action::Named => [
            "Extract to named folder",
            "解压到同名文件夹",
            "解壓縮至同名資料夾",
            "同名フォルダーに展開",
        ],
        Action::Extract => [
            "Extract files…",
            "解压文件…",
            "解壓縮檔案…",
            "ファイルを展開…",
        ],
        Action::Add => [
            "Add to archive…",
            "添加到压缩包…",
            "加入壓縮檔…",
            "圧縮ファイルに追加…",
        ],
        Action::Quick => ["Quick add", "快速压缩", "快速壓縮", "クイック圧縮"],
    }
}

fn mime_types(extension: &str) -> Option<&'static [&'static str]> {
    Some(match extension {
        ".zip" => &["application/zip"],
        ".7z" => &["application/x-7z-compressed"],
        ".rar" | ".rar5" => &["application/vnd.rar", "application/x-rar"],
        ".tar" => &["application/x-tar"],
        ".gz" => &["application/gzip", "application/x-gzip"],
        ".bz2" => &["application/x-bzip2"],
        ".xz" => &["application/x-xz"],
        ".zst" => &["application/zstd", "application/x-zstd"],
        ".tgz" => &["application/x-compressed-tar"],
        ".tbz2" => &["application/x-bzip2-compressed-tar"],
        ".txz" => &["application/x-xz-compressed-tar"],
        ".tzst" => &["application/x-zstd-compressed-tar"],
        ".cab" => &["application/vnd.ms-cab-compressed"],
        ".iso" => &[
            "application/vnd.efi.iso",
            "application/x-iso9660-image",
            "application/x-cd-image",
        ],
        ".wim" => &["application/x-ms-wim"],
        ".lzh" => &["application/x-lha", "application/x-lzh-compressed"],
        ".arj" => &["application/x-arj"],
        ".cpio" => &["application/x-cpio"],
        ".deb" => &["application/vnd.debian.binary-package", "application/x-deb"],
        ".rpm" => &["application/x-rpm"],
        _ => return None,
    })
}
