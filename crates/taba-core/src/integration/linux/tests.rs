use super::*;
use std::os::unix::{ffi::OsStringExt, fs::PermissionsExt};

fn fixture() -> (tempfile::TempDir, Platform) {
    let temporary = tempfile::tempdir().unwrap();
    let platform = Platform::at(temporary.path().join("share")).unwrap();
    (temporary, platform)
}

fn text(entry: &Entry) -> &str {
    std::str::from_utf8(&entry.data).unwrap()
}

#[test]
fn openwith_uses_explicit_open_and_separate_file_list() {
    let (_temporary, platform) = fixture();
    let entries = platform
        .render(Path::new("/opt/Taba 中文/taba"), &Selection::all())
        .unwrap();
    let desktop = text(&entries[DESKTOP]);
    assert!(desktop.contains("Exec=\"/opt/Taba 中文/taba\" --gui --action open -- %F\n"));
    assert!(!desktop.contains("%f"));
    assert_eq!(entries[DESKTOP].kind, 0o644);
    for locale in ["Name=", "Name[zh_CN]=", "Name[zh_TW]=", "Name[ja]="] {
        assert!(desktop.contains(locale));
        assert!(text(&entries[DOLPHIN]).contains(locale));
    }
}

#[test]
fn desktop_and_dolphin_escape_executable_and_percent() {
    let (_temporary, platform) = fixture();
    for executable in [
        "/opt/中文 空格/taba",
        "/opt/a'\"b\\c`d$()/taba",
        "/opt/100% =x/taba",
        "/opt/--/taba",
    ] {
        let entries = platform
            .render(Path::new(executable), &Selection::all())
            .unwrap();
        let expected = desktop_executable(Path::new(executable)).unwrap();
        for id in [DESKTOP, DOLPHIN] {
            let rendered = text(&entries[id]);
            assert!(rendered.contains(&format!("Exec={expected} --gui --action open -- %F\n")));
            assert_eq!(
                rendered.contains("Exec=/usr/bin/setsid -- "),
                executable.contains('%')
            );
        }
        if executable.contains('%') {
            assert!(expected.contains("100%%"));
        }
    }
}

#[test]
fn invalid_executable_paths_are_rejected_without_writes() {
    let (temporary, platform) = fixture();
    for executable in [
        "taba",
        "/opt/../bin/taba",
        "/opt/a\ntaba",
        "/opt/a\rtaba",
        "/opt/a\ttaba",
        "/opt/a\0taba",
        "/",
    ] {
        assert!(
            platform
                .render(Path::new(executable), &Selection::all())
                .is_err(),
            "{executable:?}"
        );
        assert!(
            platform.legacy(Path::new(executable)).is_err(),
            "{executable:?}"
        );
    }
    let invalid = PathBuf::from(std::ffi::OsString::from_vec(b"/opt/\xff/taba".to_vec()));
    assert!(platform.render(&invalid, &Selection::all()).is_err());
    assert!(fs::read_dir(temporary.path()).unwrap().next().is_none());
}

#[test]
fn nautilus_scripts_are_static_shell_commands_for_each_action() {
    let (_temporary, platform) = fixture();
    let executable = Path::new("/opt/中文 ' \" $()` 100% \\/taba");
    let entries = platform.render(executable, &Selection::all()).unwrap();
    for action in Action::ALL {
        let entry = &entries[script_id(action)];
        assert_eq!(entry.kind, 0o755);
        assert_eq!(
            text(entry),
            format!(
                "#!/bin/sh\nexec {} --gui --action {} --nautilus\n",
                shell_executable(executable).unwrap(),
                action.key()
            )
        );
        assert!(!text(entry).contains("$@"));
        assert!(!text(entry).contains("SELECTED_"));
    }
}

#[test]
fn selection_groups_are_independent_and_mimes_cover_every_extension() {
    let (_temporary, platform) = fixture();
    let executable = Path::new("/opt/taba");
    let mut selection = Selection::all();
    selection.actions.clear();
    let entries = platform.render(executable, &selection).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries.contains_key(DESKTOP));
    selection.extensions.clear();
    assert!(platform.render(executable, &selection).unwrap().is_empty());
    selection.actions.insert(Action::Quick);
    let entries = platform.render(executable, &selection).unwrap();
    assert_eq!(entries.len(), 2);
    assert!(text(&entries[DOLPHIN]).contains("Actions=quick-add;\n"));
    assert!(!text(&entries[DOLPHIN]).contains("[Desktop Action open]"));
    assert!(entries.contains_key(script_id(Action::Quick)));
    for extension in EXTENSIONS {
        let selection = Selection {
            extensions: [extension.to_string()].into(),
            actions: BTreeSet::new(),
        };
        let entries = platform.render(executable, &selection).unwrap();
        let rendered = text(&entries[DESKTOP]);
        assert!(rendered.contains("MimeType=application/"), "{extension}");
    }
    selection.extensions.insert(".ZIP".into());
    assert!(platform.render(executable, &selection).is_err());
    selection.extensions = ["../../elsewhere".into()].into();
    assert!(platform.render(executable, &selection).is_err());
}

#[test]
fn legacy_matches_python_v1_bytes() {
    let (_temporary, platform) = fixture();
    let executable = Path::new("/opt/Taba 中文 ' = % \" $ ` \\/taba");
    let entries = platform.legacy(executable).unwrap();
    assert_eq!(entries.len(), 1);
    let quoted = r#""/opt/Taba 中文 ' = %% \\" \\$ \\` \\\\/taba""#;
    assert_eq!(
        text(&entries[DESKTOP]),
        format!(
            "[Desktop Entry]\nType=Application\nName=Taba\nComment=压缩包管理器\nExec={quoted} --gui -- %f\nIcon=taba\nTerminal=false\nCategories=Utility;Archiving;\nMimeType=application/zip;application/x-7z-compressed;application/vnd.rar;application/x-rar;\n"
        )
    );
    assert_eq!(entries[DESKTOP].kind, 0o644);
}

#[test]
fn legacy_is_byte_identical_to_the_shipped_python_renderer() {
    let (_temporary, platform) = fixture();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/association.py");
    for executable in [
        "/opt/taba",
        "/opt/中文 空格/taba",
        "/opt/100% =x/taba",
        "/opt/a'\"b\\c`d$()/taba",
    ] {
        let output = std::process::Command::new("/usr/bin/python3")
            .args(["-I", "-B", "-c", "import runpy,sys; from pathlib import Path; api=runpy.run_path(sys.argv[1]); sys.stdout.write(api['XdgDesktop']('/synthetic/share').desktop_text(Path(sys.argv[2])))"])
            .arg(&script)
            .arg(executable)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            platform.legacy(Path::new(executable)).unwrap()[DESKTOP].data,
            output.stdout,
            "{executable:?}"
        );
    }
}

#[test]
fn executable_quoting_has_literal_expected_output() {
    assert_eq!(
        quote_desktop(Path::new("/opt/taba")).unwrap(),
        r#""/opt/taba""#
    );
    assert_eq!(
        quote_desktop(Path::new("/opt/a'\"b\\c`d$()/taba")).unwrap(),
        r#""/opt/a'\\"b\\\\c\\`d\\$()/taba""#
    );
    assert_eq!(
        desktop_executable(Path::new("/opt/100% =x/taba")).unwrap(),
        r#"/usr/bin/setsid -- "/opt/100%% =x/taba""#
    );
    assert_eq!(
        shell_executable(Path::new("/opt/a'b \" $`%\\/taba")).unwrap(),
        r#"'/opt/a'\''b " $`%\/taba'"#
    );
}

#[test]
fn static_nautilus_scripts_execute_the_exact_fixed_argv() {
    let (temporary, platform) = fixture();
    let executable = temporary
        .path()
        .join("中文 ' \" $()` 100% \\ -- =")
        .join("taba");
    fs::create_dir(executable.parent().unwrap()).unwrap();
    fs::write(
        &executable,
        b"#!/bin/sh\nprintf '%s\\000' \"$@\" > \"$TABA_TEST_RECORD\"\n",
    )
    .unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    let entries = platform.render(&executable, &Selection::all()).unwrap();
    let record = temporary.path().join("argv");
    for action in Action::ALL {
        let script = temporary.path().join("script");
        fs::write(&script, &entries[script_id(action)].data).unwrap();
        let output = std::process::Command::new("/bin/sh")
            .arg(&script)
            .args([
                "ignored source.zip",
                "100%.zip",
                "--",
                "line\nbreak.zip",
                "$(ignored).zip",
            ])
            .env_clear()
            .env("HOME", temporary.path())
            .env("XDG_RUNTIME_DIR", temporary.path())
            .env(
                "NAUTILUS_SCRIPT_SELECTED_URIS",
                "file:///synthetic/100%25.zip\n",
            )
            .env(
                "NAUTILUS_SCRIPT_SELECTED_FILE_PATHS",
                "/synthetic/100%.zip\n",
            )
            .env("TABA_TEST_RECORD", &record)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read(&record).unwrap(),
            format!("--gui\0--action\0{}\0--nautilus\0", action.key()).into_bytes()
        );
    }
}

#[test]
fn desktop_files_pass_the_installed_freedesktop_validator() {
    let (temporary, platform) = fixture();
    let validator = Path::new("/usr/bin/desktop-file-validate");
    if !validator.is_file() {
        eprintln!("desktop-file-validate unavailable, external validation skipped");
        return;
    }
    for executable in [
        "/opt/中文 空格/taba",
        "/opt/a'\"b\\c`d$()/taba",
        "/opt/100% =x/taba",
    ] {
        let entries = platform
            .render(Path::new(executable), &Selection::all())
            .unwrap();
        let desktop = temporary.path().join("taba.desktop");
        fs::write(&desktop, &entries[DESKTOP].data).unwrap();
        let output = std::process::Command::new(validator)
            .arg(&desktop)
            .env_clear()
            .env("HOME", temporary.path())
            .env("XDG_RUNTIME_DIR", temporary.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{executable:?}\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn real_install_compare_replace_remove_and_prune() {
    let (temporary, platform) = fixture();
    let entries = platform
        .render(Path::new("/opt/taba"), &Selection::all())
        .unwrap();
    let created = platform.missing_parents(&entries).unwrap();
    assert!(created.contains("."));
    assert!(created.contains("applications"));
    assert!(created.contains("nautilus/scripts/Taba"));
    for (id, entry) in &entries {
        assert_eq!(platform.read(id).unwrap(), None);
        platform.replace(id, None, Some(entry)).unwrap();
        assert_eq!(platform.read(id).unwrap().as_ref(), Some(entry));
        assert_eq!(
            fs::metadata(platform.data_home.join(id))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            entry.kind
        );
    }
    assert!(platform.missing_parents(&entries).unwrap().is_empty());
    let original = &entries[DESKTOP];
    let mut updated = original.clone();
    updated.data.extend_from_slice(b"\nX-Taba-Test=true\n");
    platform
        .replace(DESKTOP, Some(original), Some(&updated))
        .unwrap();
    assert!(platform.replace(DESKTOP, Some(original), None).is_err());
    assert_eq!(platform.read(DESKTOP).unwrap(), Some(updated.clone()));
    platform
        .replace(DESKTOP, Some(&updated), Some(original))
        .unwrap();
    for (id, entry) in &entries {
        platform.replace(id, Some(entry), None).unwrap();
    }
    platform.prune(&created).unwrap();
    assert!(fs::read_dir(temporary.path()).unwrap().next().is_none());
}

#[test]
fn legacy_umask_modes_survive_migration_and_rollback() {
    for mode in [0o600, 0o640, 0o644] {
        let (_temporary, platform) = fixture();
        let executable = Path::new("/opt/taba");
        let mut legacy = platform
            .legacy(executable)
            .unwrap()
            .remove(DESKTOP)
            .unwrap();
        legacy.kind = mode;
        fs::create_dir_all(platform.data_home.join("applications")).unwrap();
        fs::write(platform.data_home.join(DESKTOP), &legacy.data).unwrap();
        fs::set_permissions(
            platform.data_home.join(DESKTOP),
            fs::Permissions::from_mode(mode),
        )
        .unwrap();
        assert_eq!(platform.read(DESKTOP).unwrap(), Some(legacy.clone()));
        let current = platform
            .render(executable, &Selection::all())
            .unwrap()
            .remove(DESKTOP)
            .unwrap();
        assert_eq!(current.kind, 0o644);
        platform
            .replace(DESKTOP, Some(&legacy), Some(&current))
            .unwrap();
        assert_eq!(platform.read(DESKTOP).unwrap(), Some(current.clone()));
        platform
            .replace(DESKTOP, Some(&current), Some(&legacy))
            .unwrap();
        assert_eq!(platform.read(DESKTOP).unwrap(), Some(legacy.clone()));
        assert_eq!(
            fs::metadata(platform.data_home.join(DESKTOP))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            mode
        );
        platform.replace(DESKTOP, Some(&legacy), None).unwrap();
    }
}

#[test]
fn ancestors_and_mime_database_cache_are_never_pruned() {
    let temporary = tempfile::tempdir().unwrap();
    let ancestor = temporary.path().join("home/.local");
    let platform = Platform::at(ancestor.join("share")).unwrap();
    let entries = platform
        .render(Path::new("/opt/taba"), &Selection::all())
        .unwrap();
    let created = platform.missing_parents(&entries).unwrap();
    assert!(
        created
            .iter()
            .all(|id| id == "." || DIRECTORIES.contains(&id.as_str()))
    );
    for (id, entry) in &entries {
        platform.replace(id, None, Some(entry)).unwrap();
    }
    fs::write(
        platform.data_home.join("applications/mimeinfo.cache"),
        b"[MIME Cache]\n",
    )
    .unwrap();
    for (id, entry) in &entries {
        platform.replace(id, Some(entry), None).unwrap();
    }
    platform.prune(&created).unwrap();
    assert_eq!(
        fs::read(platform.data_home.join("applications/mimeinfo.cache")).unwrap(),
        b"[MIME Cache]\n"
    );
    assert!(ancestor.is_dir());
    assert!(platform.prune(&["@data-parent/1".into()].into()).is_err());
    assert!(platform.prune(&["..".into()].into()).is_err());
}

#[test]
fn parents_tracks_only_the_current_entry_set() {
    let (_temporary, platform) = fixture();
    let executable = Path::new("/opt/taba");
    let all = platform.render(executable, &Selection::all()).unwrap();
    assert_eq!(
        platform.parents(&all).unwrap(),
        [
            ".",
            "applications",
            "kio",
            "kio/servicemenus",
            "nautilus",
            "nautilus/scripts",
            "nautilus/scripts/Taba"
        ]
        .map(String::from)
        .into()
    );
    let selected = platform
        .render(
            executable,
            &Selection {
                extensions: [".zip".into()].into(),
                actions: BTreeSet::new(),
            },
        )
        .unwrap();
    assert_eq!(
        platform.parents(&selected).unwrap(),
        [".".into(), "applications".into()].into()
    );
    assert!(platform.parents(&Entries::new()).unwrap().is_empty());
    assert!(
        platform
            .parents(&[("applications/unknown.desktop".into(), all[DESKTOP].clone())].into())
            .is_err()
    );
}

#[test]
fn preexisting_third_party_files_and_parents_survive() {
    let (_temporary, platform) = fixture();
    let entries = platform
        .render(Path::new("/opt/taba"), &Selection::all())
        .unwrap();
    fs::create_dir_all(platform.data_home.join("applications")).unwrap();
    fs::write(
        platform.data_home.join("applications/other.desktop"),
        b"third party",
    )
    .unwrap();
    let created = platform.missing_parents(&entries).unwrap();
    assert!(!created.contains("applications"));
    for (id, entry) in &entries {
        platform.replace(id, None, Some(entry)).unwrap();
    }
    fs::write(
        platform.data_home.join("kio/servicemenus/other.desktop"),
        b"third party menu",
    )
    .unwrap();
    fs::write(platform.data_home.join(DESKTOP), b"modified by user").unwrap();
    assert!(
        platform
            .replace(DESKTOP, Some(&entries[DESKTOP]), None)
            .is_err()
    );
    assert_eq!(
        fs::read(platform.data_home.join(DESKTOP)).unwrap(),
        b"modified by user"
    );
    for (id, entry) in &entries {
        if id != DESKTOP {
            platform.replace(id, Some(entry), None).unwrap();
        }
    }
    platform.prune(&created).unwrap();
    assert_eq!(
        fs::read(platform.data_home.join("applications/other.desktop")).unwrap(),
        b"third party"
    );
    assert_eq!(
        fs::read(platform.data_home.join("kio/servicemenus/other.desktop")).unwrap(),
        b"third party menu"
    );
}

#[test]
fn links_special_files_and_unlisted_destinations_are_refused() {
    let (temporary, platform) = fixture();
    let outside = temporary.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), b"untouched").unwrap();
    fs::create_dir_all(&platform.data_home).unwrap();
    std::os::unix::fs::symlink(&outside, platform.data_home.join("applications")).unwrap();
    let entry = Entry {
        data: b"candidate".to_vec(),
        kind: 0o644,
    };
    assert_eq!(platform.read(DESKTOP).unwrap_err().code, Code::Changed);
    assert_eq!(
        platform
            .replace(DESKTOP, None, Some(&entry))
            .unwrap_err()
            .code,
        Code::Changed
    );
    assert!(
        platform
            .missing_parents(&[(DESKTOP.into(), entry.clone())].into())
            .is_err()
    );
    assert!(platform.prune(&["applications".into()].into()).is_err());
    assert_eq!(fs::read(outside.join("keep")).unwrap(), b"untouched");
    for id in [
        "../outside/keep",
        "/tmp/taba.desktop",
        "applications/../outside/keep",
        "applications/other.desktop",
        "nautilus/scripts/Taba/custom",
        "",
        "applications//taba.desktop",
    ] {
        assert_eq!(platform.read(id).unwrap_err().code, Code::Changed, "{id}");
        assert_eq!(
            platform.replace(id, None, Some(&entry)).unwrap_err().code,
            Code::Changed,
            "{id}"
        );
        assert!(
            platform
                .missing_parents(&[(id.into(), entry.clone())].into())
                .is_err(),
            "{id}"
        );
    }
    assert!(platform.prune(&["../outside".into()].into()).is_err());
}

#[test]
fn gio_launch_preserves_special_file_names_for_the_open_action() {
    use std::os::unix::ffi::OsStrExt;
    let (temporary, platform) = fixture();
    let gio = Path::new("/usr/bin/gio");
    if !gio.is_file() {
        eprintln!("gio unavailable, desktop launch validation skipped");
        return;
    }
    let executable = temporary
        .path()
        .join("exe 中文 ' \" $()` 100% \\ -- =")
        .join("taba");
    fs::create_dir(executable.parent().unwrap()).unwrap();
    fs::write(
        &executable,
        b"#!/bin/sh\nprintf '%s\\000' \"$@\" > \"$TABA_TEST_RECORD\"\n",
    )
    .unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    let entries = platform.render(&executable, &Selection::all()).unwrap();
    let application = platform.data_home.join(DESKTOP);
    fs::create_dir_all(application.parent().unwrap()).unwrap();
    fs::write(&application, &entries[DESKTOP].data).unwrap();
    fs::set_permissions(
        &application,
        fs::Permissions::from_mode(entries[DESKTOP].kind),
    )
    .unwrap();
    let names: [&[u8]; 7] = [
        b"space and \xce\xbb.zip",
        b"quote'\" and \\ slash.zip",
        b"100% and $() and `tick`.zip",
        b"--dash-leading.zip",
        b"line\nbreak.zip",
        b"tab\tname.zip",
        b"trailing\\",
    ];
    let mut paths = Vec::new();
    for name in names {
        let path = temporary.path().join(OsStr::from_bytes(name));
        fs::write(&path, b"synthetic").unwrap();
        paths.push(path);
    }
    let record = temporary.path().join("argv");
    let mut command = std::process::Command::new(gio);
    command.arg("launch").arg(&application).args(&paths);
    let output = command
        .env_clear()
        .env("HOME", temporary.path())
        .env("XDG_DATA_HOME", &platform.data_home)
        .env("XDG_CONFIG_HOME", temporary.path().join("config"))
        .env("XDG_CACHE_HOME", temporary.path().join("cache"))
        .env("XDG_RUNTIME_DIR", temporary.path())
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={}", temporary.path().join("no-bus").display()),
        )
        .env("DISPLAY", "")
        .env("WAYLAND_DISPLAY", "")
        .env("TABA_TEST_RECORD", &record)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let actual = fs::read(&record).unwrap();
    let mut expected = b"--gui\0--action\0open\0--\0".to_vec();
    for path in paths {
        expected.extend_from_slice(path.as_os_str().as_bytes());
        expected.push(0);
    }
    assert_eq!(actual, expected);
}

#[test]
fn notify_uses_only_the_private_xdg_tree_and_never_prunes_cache() {
    let (_temporary, platform) = fixture();
    let entries = platform
        .render(
            Path::new("/opt/taba"),
            &Selection {
                extensions: [".zip".into()].into(),
                actions: BTreeSet::new(),
            },
        )
        .unwrap();
    for (id, entry) in &entries {
        platform.replace(id, None, Some(entry)).unwrap();
    }
    platform.notify().unwrap();
    let cache = platform.data_home.join("applications/mimeinfo.cache");
    assert!(fs::symlink_metadata(&cache).unwrap().is_file());
    let before = fs::read(&cache).unwrap();
    assert!(
        std::str::from_utf8(&before)
            .unwrap()
            .contains("application/zip")
    );
    let created = platform.missing_parents(&entries).unwrap();
    for (id, entry) in &entries {
        platform.replace(id, Some(entry), None).unwrap();
    }
    platform.prune(&created).unwrap();
    assert_eq!(fs::read(&cache).unwrap(), before);
}

#[test]
fn leaf_symlinks_hardlinks_and_directory_entries_are_preserved() {
    for kind in ["symlink", "dangling", "hardlink", "directory", "fifo"] {
        let (temporary, platform) = fixture();
        fs::create_dir_all(platform.data_home.join("applications")).unwrap();
        let outside = temporary.path().join("outside");
        fs::write(&outside, b"untouched").unwrap();
        let destination = platform.data_home.join(DESKTOP);
        match kind {
            "symlink" => std::os::unix::fs::symlink(&outside, &destination).unwrap(),
            "dangling" => {
                std::os::unix::fs::symlink(temporary.path().join("missing"), &destination).unwrap()
            }
            "hardlink" => fs::hard_link(&outside, &destination).unwrap(),
            "directory" => fs::create_dir(&destination).unwrap(),
            "fifo" => {
                use std::os::unix::ffi::OsStrExt;
                let name = std::ffi::CString::new(destination.as_os_str().as_bytes()).unwrap();
                assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            }
            _ => unreachable!(),
        }
        assert!(platform.read(DESKTOP).is_err(), "{kind}");
        let entry = Entry {
            data: b"candidate".to_vec(),
            kind: 0o644,
        };
        assert!(
            platform.replace(DESKTOP, None, Some(&entry)).is_err(),
            "{kind}"
        );
        assert!(
            platform.replace(DESKTOP, Some(&entry), None).is_err(),
            "{kind}"
        );
        assert_eq!(fs::read(outside).unwrap(), b"untouched");
        assert!(fs::symlink_metadata(destination).is_ok());
    }
}

#[test]
fn unmanaged_file_modes_are_not_adopted_as_ours() {
    for mode in [0o400, 0o700, 0o660, 0o4755] {
        let (_temporary, platform) = fixture();
        fs::create_dir_all(platform.data_home.join("applications")).unwrap();
        let path = platform.data_home.join(DESKTOP);
        fs::write(&path, b"synthetic bytes").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        assert!(platform.read(DESKTOP).is_err(), "{mode:o}");
        assert_eq!(fs::read(&path).unwrap(), b"synthetic bytes");
    }
}

#[test]
fn xdg_paths_are_lossless_absolute_and_render_is_side_effect_free() {
    use std::ffi::OsStr;
    assert_eq!(
        data_home(Some(OsStr::new("/tmp/中文 % data")), None).unwrap(),
        Path::new("/tmp/中文 % data")
    );
    assert_eq!(
        data_home(None, Some(OsStr::new("/tmp/private-home"))).unwrap(),
        Path::new("/tmp/private-home/.local/share")
    );
    assert_eq!(
        data_home(Some(OsStr::new("")), Some(OsStr::new("/tmp/private-home"))).unwrap(),
        Path::new("/tmp/private-home/.local/share")
    );
    assert!(data_home(Some(OsStr::new("relative")), None).is_err());
    assert!(data_home(None, None).is_err());
    assert!(data_home(Some(OsStr::new("/tmp/../etc")), None).is_err());
    let invalid = std::ffi::OsString::from_vec(b"/tmp/\xff".to_vec());
    assert!(data_home(Some(&invalid), None).is_err());
    let (temporary, platform) = fixture();
    assert_eq!(platform.context(), platform.data_home.to_str().unwrap());
    platform
        .render(Path::new("/opt/taba"), &Selection::all())
        .unwrap();
    platform.legacy(Path::new("/opt/taba")).unwrap();
    assert!(fs::read_dir(temporary.path()).unwrap().next().is_none());
}

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const OTHER_TOKEN: &str = "fedcba9876543210fedcba9876543210";

fn staged_path(platform: &Platform, token: &str, id: &str) -> PathBuf {
    platform.data_home.join(id).parent().unwrap().join(format!(
        ".taba-integration-{token}-{}",
        &crate::sha256_hex(id.as_bytes())[..16]
    ))
}

fn write_entry(path: &Path, entry: &Entry) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, &entry.data).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(entry.kind)).unwrap();
}

fn entry(text: String, kind: u32) -> Entry {
    Entry {
        data: text.into_bytes(),
        kind,
    }
}

#[test]
fn recoverable_stage_names_and_tokens_are_strict() {
    let (temporary, platform) = fixture();
    for (id, digest) in [
        (DESKTOP, "8ca04273ba7ec664"),
        (DOLPHIN, "369adb5292f7d29f"),
        (SCRIPTS[1], "9ee7707996c37757"),
    ] {
        assert_eq!(
            staging_name(TOKEN, id).unwrap().to_str().unwrap(),
            format!(".taba-integration-{TOKEN}-{digest}")
        );
    }
    platform.begin(TOKEN).unwrap();
    for token in [
        "",
        "0123456789abcdef0123456789abcde",
        "0123456789abcdef0123456789abcdef0",
        "0123456789ABCDEF0123456789ABCDEF",
        "0123456789abcdef0123456789abcdeg",
        "../3456789abcdef0123456789abcdef",
        "0123456789abcdef0123456789abcde\0",
    ] {
        assert_eq!(platform.begin(token).unwrap_err().code, Code::Changed);
        assert_eq!(
            platform
                .reclaim(token, DESKTOP, |_| panic!("invalid token was read"))
                .unwrap_err()
                .code,
            Code::Changed
        );
        assert_eq!(platform.token.borrow().as_deref(), Some(TOKEN));
    }
    assert!(fs::read_dir(temporary.path()).unwrap().next().is_none());
}

#[test]
fn tokenized_replace_refuses_an_existing_stage_for_the_relative_id() {
    for operation in ["install", "replace", "remove"] {
        let (_temporary, platform) = fixture();
        let id = SCRIPTS[1];
        let original = entry("original".into(), 0o755);
        let replacement = entry("replacement".into(), 0o755);
        let before = (operation != "install").then_some(&original);
        let after = (operation != "remove").then_some(&replacement);
        if let Some(before) = before {
            write_entry(&platform.data_home.join(id), before);
        }
        let scratch = staged_path(&platform, TOKEN, id);
        let foreign = entry("foreign stage must survive".into(), 0o600);
        write_entry(&scratch, &foreign);
        let metadata = fs::metadata(&scratch).unwrap();
        platform.begin(TOKEN).unwrap();
        assert_eq!(
            platform.replace(id, before, after).unwrap_err().code,
            Code::Changed,
            "{operation}"
        );
        assert_eq!(platform.read(id).unwrap().as_ref(), before);
        assert_eq!(fs::read(&scratch).unwrap(), foreign.data);
        assert_eq!(fs::metadata(&scratch).unwrap().ino(), metadata.ino());
    }
}

#[test]
fn reclaim_only_removes_the_matching_token_id_and_fingerprint() {
    let (_temporary, platform) = fixture();
    let id = SCRIPTS[1];
    let expected = entry("complete staged contents".into(), 0o755);
    let fingerprint = crate::sha256_hex(&expected.data);
    let scratch = staged_path(&platform, TOKEN, id);
    write_entry(&scratch, &expected);
    let other_token = staged_path(&platform, OTHER_TOKEN, id);
    write_entry(&other_token, &expected);
    let other_id = staged_path(&platform, TOKEN, SCRIPTS[0]);
    write_entry(&other_id, &expected);
    let unlisted = scratch.parent().unwrap().join(".taba-integration-unlisted");
    write_entry(&unlisted, &expected);
    let target = platform.data_home.join(id);
    fs::write(&target, b"target changed by another program").unwrap();
    platform.begin(OTHER_TOKEN).unwrap();
    platform
        .reclaim("00000000000000000000000000000000", id, |_| {
            panic!("an absent stage was read")
        })
        .unwrap();
    platform
        .reclaim(TOKEN, SCRIPTS[2], |_| panic!("a different id was read"))
        .unwrap();
    assert!(scratch.is_file());
    platform
        .reclaim(TOKEN, id, |entry| {
            entry.kind == expected.kind && crate::sha256_hex(&entry.data) == fingerprint
        })
        .unwrap();
    assert!(!scratch.exists());
    platform
        .reclaim(TOKEN, id, |_| panic!("repeated reclaim was not a no-op"))
        .unwrap();
    for path in [other_token, other_id, unlisted] {
        assert_eq!(fs::read(path).unwrap(), expected.data);
    }
    assert_eq!(
        fs::read(target).unwrap(),
        b"target changed by another program"
    );
    assert_eq!(
        platform
            .reclaim(TOKEN, "../outside", |_| true)
            .unwrap_err()
            .code,
        Code::Changed
    );
}

#[test]
fn reclaim_preserves_partial_foreign_and_wrong_mode_stages() {
    let expected = entry("complete staged contents".into(), 0o755);
    let fingerprint = crate::sha256_hex(&expected.data);
    for candidate in [
        entry(String::new(), 0o600),
        entry("complete staged".into(), 0o600),
        entry("foreign staged contents!".into(), 0o755),
        entry(text(&expected).into(), 0o644),
    ] {
        let (_temporary, platform) = fixture();
        let scratch = staged_path(&platform, TOKEN, SCRIPTS[1]);
        write_entry(&scratch, &candidate);
        let metadata = fs::metadata(&scratch).unwrap();
        assert_eq!(
            platform
                .reclaim(TOKEN, SCRIPTS[1], |entry| {
                    entry.kind == expected.kind && crate::sha256_hex(&entry.data) == fingerprint
                })
                .unwrap_err()
                .code,
            Code::Changed
        );
        assert_eq!(fs::read(&scratch).unwrap(), candidate.data);
        assert_eq!(fs::metadata(&scratch).unwrap().ino(), metadata.ino());
        assert_eq!(
            fs::metadata(&scratch).unwrap().mode() & 0o7777,
            candidate.kind
        );
    }
}

#[test]
fn reclaim_preserves_links_and_special_stages_without_calling_owned() {
    for kind in ["symlink", "dangling", "hardlink", "directory", "fifo"] {
        let (temporary, platform) = fixture();
        let scratch = staged_path(&platform, TOKEN, SCRIPTS[1]);
        fs::create_dir_all(scratch.parent().unwrap()).unwrap();
        let outside = temporary.path().join("outside");
        fs::write(&outside, b"untouched").unwrap();
        match kind {
            "symlink" => std::os::unix::fs::symlink(&outside, &scratch).unwrap(),
            "dangling" => {
                std::os::unix::fs::symlink(temporary.path().join("missing"), &scratch).unwrap()
            }
            "hardlink" => fs::hard_link(&outside, &scratch).unwrap(),
            "directory" => fs::create_dir(&scratch).unwrap(),
            "fifo" => {
                let name = CString::new(scratch.as_os_str().as_bytes()).unwrap();
                assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            }
            _ => unreachable!(),
        }
        let metadata = fs::symlink_metadata(&scratch).unwrap();
        assert_eq!(
            platform
                .reclaim(TOKEN, SCRIPTS[1], |_| panic!("{kind} was read"))
                .unwrap_err()
                .code,
            Code::Changed,
            "{kind}"
        );
        assert_eq!(
            fs::symlink_metadata(&scratch).unwrap().ino(),
            metadata.ino()
        );
        assert_eq!(fs::read(outside).unwrap(), b"untouched");
    }
}

#[test]
fn reclaim_revalidates_the_stage_and_directory_after_owned_returns() {
    for kind in [
        "same bytes",
        "foreign bytes",
        "symlink",
        "in-place",
        "parent",
    ] {
        let (temporary, platform) = fixture();
        let scratch = staged_path(&platform, TOKEN, SCRIPTS[1]);
        let expected = entry("complete staged contents".into(), 0o755);
        write_entry(&scratch, &expected);
        let captured = temporary.path().join("captured");
        let original_inode = fs::metadata(&scratch).unwrap().ino();
        assert_eq!(
            platform
                .reclaim(TOKEN, SCRIPTS[1], |captured_entry| {
                    assert_eq!(captured_entry, &expected);
                    match kind {
                        "parent" => {
                            fs::rename(scratch.parent().unwrap(), &captured).unwrap();
                            write_entry(&scratch, &expected);
                        }
                        "in-place" => fs::write(&scratch, b"modified after fingerprint").unwrap(),
                        _ => {
                            fs::rename(&scratch, &captured).unwrap();
                            if kind == "symlink" {
                                std::os::unix::fs::symlink(&captured, &scratch).unwrap();
                            } else if kind == "same bytes" {
                                write_entry(&scratch, &expected);
                            } else {
                                write_entry(&scratch, &entry("foreign".into(), 0o644));
                            }
                        }
                    }
                    true
                })
                .unwrap_err()
                .code,
            Code::Changed,
            "{kind}"
        );
        assert!(fs::symlink_metadata(&scratch).is_ok(), "{kind}");
        if kind != "in-place" {
            let saved = if kind == "parent" {
                captured.join(scratch.file_name().unwrap())
            } else {
                captured
            };
            assert_eq!(fs::metadata(&saved).unwrap().ino(), original_inode);
            assert_eq!(fs::read(saved).unwrap(), expected.data);
        }
    }
}

#[test]
fn tokenized_replace_preserves_legacy_modes_and_leaves_no_stage() {
    for mode in [0o600, 0o640, 0o644, 0o755] {
        let (_temporary, platform) = fixture();
        let before = entry("before".into(), mode);
        let after = entry("after".into(), 0o644);
        platform.begin(TOKEN).unwrap();
        for (before, after) in [
            (None, Some(&before)),
            (Some(&before), Some(&after)),
            (Some(&after), Some(&before)),
            (Some(&before), None),
        ] {
            platform.replace(DESKTOP, before, after).unwrap();
            assert_eq!(platform.read(DESKTOP).unwrap().as_ref(), after);
            assert!(!staged_path(&platform, TOKEN, DESKTOP).exists());
            assert_eq!(
                fs::read_dir(platform.data_home.join("applications"))
                    .unwrap()
                    .count(),
                usize::from(after.is_some())
            );
        }
    }
}

#[test]
fn sigkill_during_rename_leaves_only_the_recoverable_stage() {
    const CHILD_ROOT: &str = "TABA_LINUX_INTEGRATION_SIGKILL_ROOT";
    let id = SCRIPTS[1];
    let before = entry("before interrupted replace".into(), 0o755);
    let after = entry("after interrupted replace".into(), 0o755);
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        let platform = Platform::at(root.into()).unwrap();
        platform.begin(TOKEN).unwrap();
        platform.replace(id, Some(&before), Some(&after)).unwrap();
        panic!("strace did not interrupt renameat2");
    }
    let strace = Path::new("/usr/bin/strace");
    if !strace.is_file() {
        eprintln!("strace unavailable, SIGKILL injection validation skipped");
        return;
    }
    let (temporary, platform) = fixture();
    write_entry(&platform.data_home.join(id), &before);
    let runtime = temporary.path().join("runtime");
    fs::create_dir(&runtime).unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
    let trace = temporary.path().join("rename.strace");
    let output = std::process::Command::new(strace)
        .args([
            "-f",
            "-e",
            "trace=renameat2",
            "-e",
            "inject=renameat2:signal=SIGKILL:when=1",
            "-o",
        ])
        .arg(&trace)
        .arg(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "integration::linux::tests::sigkill_during_rename_leaves_only_the_recoverable_stage",
            "--test-threads=1",
        ])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", temporary.path())
        .env("XDG_DATA_HOME", &platform.data_home)
        .env("XDG_CONFIG_HOME", temporary.path().join("config"))
        .env("XDG_CACHE_HOME", temporary.path().join("cache"))
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("TMPDIR", &runtime)
        .env(CHILD_ROOT, &platform.data_home)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        fs::read_to_string(&trace)
            .unwrap()
            .contains("killed by SIGKILL"),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let scratch = staged_path(&platform, TOKEN, id);
    assert!(scratch.is_file());
    let names = fs::read_dir(scratch.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        names,
        [
            scratch.file_name().unwrap().to_os_string(),
            Path::new(id).file_name().unwrap().to_os_string()
        ]
        .into()
    );
    let recovered = Platform::at(platform.data_home.clone()).unwrap();
    recovered
        .reclaim(TOKEN, id, |entry| entry == &before || entry == &after)
        .unwrap();
    assert!(!scratch.exists());
    assert!(recovered.read(id).unwrap().is_some());
    recovered
        .reclaim(TOKEN, id, |_| panic!("SIGKILL recovery was not idempotent"))
        .unwrap();
}
