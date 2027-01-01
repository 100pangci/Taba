use super::*;
use std::{fs, thread, time::Duration};

fn launch(action: Action, paths: Vec<PathBuf>) -> Launch {
    Launch {
        action,
        paths,
        new_window: false,
    }
}

fn prefs() -> Preferences {
    Preferences {
        language: Language::English,
        ..Preferences::default()
    }
}

fn settle(ui: &mut Ui) {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        ui.poll();
        if !ui.is_loading() && !ui.busy() {
            return;
        }
        assert!(
            Instant::now() < until,
            "launch did not settle: {}",
            ui.message
        );
        thread::sleep(Duration::from_millis(1));
    }
}

fn browser(path: &Path) -> Ui {
    let mut ui = Ui::new(path, false, prefs());
    settle(&mut ui);
    assert!(ui.dialogs.is_empty(), "{}", ui.message);
    ui
}

fn archive(root: &Path, name: &str) -> PathBuf {
    fs::create_dir_all(root).unwrap();
    let originals = tempfile::tempdir().unwrap();
    let source = originals.path().join("payload.txt");
    fs::write(&source, b"synthetic integration regression\n").unwrap();
    let output = root.join(name);
    create(
        &output,
        &[source],
        &CreateOptions {
            level: Level::Store,
            ..Default::default()
        },
        &Control::default(),
    )
    .unwrap();
    output
}

fn state(ui: &Ui) -> (usize, u64, u64, String, String, usize) {
    (
        ui.tab_count(),
        ui.tab_id(),
        ui.serial,
        ui.message.clone(),
        ui.browser.address(),
        ui.dialogs.len(),
    )
}

#[test]
fn empty_launch_preserves_desktop_resume_and_existing_tab_policy() {
    let root = tempfile::tempdir().unwrap();
    let saved = root.path().join("saved");
    fs::create_dir(&saved).unwrap();
    let mut ui = Ui::from_launch(
        launch(Action::Open, vec![]),
        Preferences {
            last: Some(saved.clone()),
            ..prefs()
        },
    )
    .unwrap();
    assert_eq!(ui.nav.as_ref().unwrap().loc.place.source, saved);
    settle(&mut ui);
    let original = ui.tab_id();
    ui.open_launch(launch(Action::Open, vec![])).unwrap();
    assert_eq!(ui.tab_count(), 2);
    assert_ne!(ui.tab_id(), original);
    settle(&mut ui);
    assert_eq!(ui.browser.place().source, saved);
}

#[test]
fn open_binds_every_path_in_order_and_keeps_the_first_input_active() {
    let root = tempfile::tempdir().unwrap();
    let second = root.path().join("second % = folder");
    fs::create_dir(&second).unwrap();
    let first = archive(&root.path().join("first"), "synthetic.zip");
    let mut ui = Ui::from_launch(
        launch(Action::Open, vec![first.clone(), second.clone()]),
        prefs(),
    )
    .unwrap();
    assert_eq!(ui.tab_count(), 2);
    assert_eq!(ui.nav.as_ref().unwrap().loc.place.source, first);
    let first_tab = ui.tab_id();
    settle(&mut ui);
    assert_eq!(ui.browser.archive().unwrap().path, first);
    ui.tab_command(Cmd::NextTab);
    settle(&mut ui);
    assert_eq!(ui.browser.place().source, second);
    ui.activate_tab(first_tab);
    settle(&mut ui);
    assert_eq!(ui.browser.archive().unwrap().path, first);
}

#[test]
fn existing_window_opens_new_tabs_without_replacing_the_old_page() {
    let root = tempfile::tempdir().unwrap();
    let other = root.path().join("other");
    fs::create_dir(&other).unwrap();
    let mut ui = browser(root.path());
    ui.browser.pos.cursor = 1;
    let old = ui.tab_id();
    ui.open_launch(launch(
        Action::Open,
        vec![other.clone(), root.path().to_owned()],
    ))
    .unwrap();
    assert_eq!(ui.tab_count(), 3);
    settle(&mut ui);
    assert_eq!(ui.browser.place().source, other);
    ui.activate_tab(old);
    settle(&mut ui);
    assert_eq!(ui.browser.place().source, root.path());
    assert_eq!(ui.browser.pos.cursor, 1);
}

#[test]
fn tab_limit_rejects_the_entire_request_before_mutation() {
    let root = tempfile::tempdir().unwrap();
    let mut ui = browser(root.path());
    let before = state(&ui);
    assert!(
        ui.open_launch(launch(Action::Open, vec![root.path().to_owned(); 32]))
            .is_err()
    );
    assert_eq!(state(&ui), before);
    ui.open_launch(launch(Action::Open, vec![root.path().to_owned(); 31]))
        .unwrap();
    settle(&mut ui);
    assert_eq!(ui.tab_count(), 32);
    let before = state(&ui);
    assert!(ui.open_launch(launch(Action::Open, vec![])).is_err());
    assert_eq!(state(&ui), before);
    assert!(
        ui.open_launch(launch(Action::Add, vec![root.path().join("payload.txt")]))
            .is_err()
    );
    assert_eq!(state(&ui), before);
    assert!(
        Ui::from_launch(
            launch(Action::Open, vec![root.path().to_owned(); 33]),
            prefs()
        )
        .is_err()
    );
    let mut full = Ui::from_launch(
        launch(Action::Open, vec![root.path().to_owned(); 32]),
        prefs(),
    )
    .unwrap();
    settle(&mut full);
    assert_eq!(full.tab_count(), 32);
}

#[test]
fn busy_modal_native_and_closing_states_refuse_without_side_effects() {
    let root = tempfile::tempdir().unwrap();
    let path = archive(root.path(), "archive.zip");
    let mut ui = browser(root.path());
    ui.run(Operation::Test(Arc::new(
        list(&path, None, &Control::default()).unwrap(),
    )));
    let job = ui.job.as_ref().unwrap().op.clone();
    let control = ui.job.as_ref().unwrap().control.clone();
    let before = state(&ui);
    assert!(
        ui.open_launch(launch(Action::Open, vec![root.path().to_owned()]))
            .is_err()
    );
    assert_eq!(state(&ui), before);
    assert!(Arc::ptr_eq(&ui.job.as_ref().unwrap().op, &job));
    assert!(control.check().is_ok());
    settle(&mut ui);
    ui.dialogs.clear();
    ui.push(Dialog::named(Sheet::Message, "form.help", &[Button::Close]));
    let before = state(&ui);
    assert!(ui.open_launch(launch(Action::Open, vec![])).is_err());
    assert_eq!(state(&ui), before);
    ui.dialogs.clear();
    for closing in [false, true] {
        ui.pending_exit = closing;
        ui.exit = !closing;
        let before = state(&ui);
        assert!(ui.open_launch(launch(Action::Open, vec![])).is_err());
        assert_eq!(state(&ui), before);
    }
    ui.pending_exit = false;
    ui.exit = false;
    ui.native = Some(PlatformRequest::Folder);
    let before = state(&ui);
    assert!(ui.open_launch(launch(Action::Open, vec![])).is_err());
    assert_eq!(state(&ui), before);
}

#[test]
fn invalid_requests_and_loading_refuse_without_mutating_tabs() {
    let root = tempfile::tempdir().unwrap();
    let mut ui = browser(root.path());
    for request in [
        launch(Action::Open, vec![PathBuf::from("relative")]),
        launch(Action::Add, vec![]),
    ] {
        let before = state(&ui);
        assert!(ui.open_launch(request).is_err());
        assert_eq!(state(&ui), before);
    }
    ui.load(
        Place::disk(root.path()).into(),
        Travel::Refresh,
        None,
        None,
        true,
    );
    let before = state(&ui);
    assert!(ui.open_launch(launch(Action::Open, vec![])).is_err());
    assert_eq!(state(&ui), before);
}

#[test]
fn shell_entry_points_leave_existence_checks_to_workers() {
    let root = tempfile::tempdir().unwrap();
    let absent = root.path().join("not-created.zip");
    let ui = Ui::from_launch(launch(Action::Open, vec![absent.clone()]), prefs()).unwrap();
    assert_eq!(ui.nav.as_ref().unwrap().loc.place.source, absent);
    let mut ui = browser(root.path());
    ui.open_launch(launch(Action::Open, vec![absent.clone()]))
        .unwrap();
    assert_eq!(ui.nav.as_ref().unwrap().loc.place.source, absent);
}

#[test]
fn extraction_actions_preserve_each_source_and_require_confirmation() {
    let root = tempfile::tempdir().unwrap();
    let first = archive(&root.path().join("z-first"), "first.zip");
    let second = archive(&root.path().join("a-second"), "second.zip");
    for action in [Action::Here, Action::Named, Action::Extract] {
        let paths = vec![first.clone(), second.clone()];
        let mut ui = Ui::from_launch(
            launch(action, paths.clone()),
            Preferences {
                conflict: Conflict::Overwrite,
                ..prefs()
            },
        )
        .unwrap();
        settle(&mut ui);
        assert_eq!(ui.browser.place().source, first.parent().unwrap());
        let d = ui.dialogs.last().unwrap();
        assert!(
            matches!(&d.sheet, Sheet::Batch { paths: actual, test: false } if actual == &paths)
        );
        assert_eq!(
            crate::interaction::POLICIES[d.index("conflict")],
            Conflict::Fail
        );
        assert_eq!(
            d.fields.iter().any(|f| f.id == "path"),
            action == Action::Extract
        );
        assert_eq!(
            d.fields.iter().any(|f| f.id == "layout"),
            action == Action::Extract
        );
        let plans = ui.batch_plans().unwrap();
        assert_eq!(plans.infos().len(), 2);
        for info in plans.infos() {
            let expected = match action {
                Action::Here => info.source.parent().unwrap().to_owned(),
                Action::Named => suggest_dest(&info.source),
                _ => first
                    .parent()
                    .unwrap()
                    .join(suggest_dest(&info.source).file_name().unwrap()),
            };
            assert_eq!(info.dest.as_ref(), Some(&expected));
            assert!(!expected.join("payload.txt").exists());
        }
        if action != Action::Extract {
            ui.batch_edit().unwrap();
            assert!(
                !ui.dialogs
                    .last()
                    .unwrap()
                    .fields
                    .iter()
                    .any(|f| f.id == "path")
            );
            ui.apply_batch_edit().unwrap();
        }
        assert!(!ui.busy());
    }
}

#[test]
fn add_preserves_distinct_parent_mappings_and_rechecks_the_source() {
    let root = tempfile::tempdir().unwrap();
    let paths: Vec<_> = ["z-first", "a-second"]
        .into_iter()
        .map(|name| {
            let dir = root.path().join(name);
            fs::create_dir(&dir).unwrap();
            let path = dir.join("same.txt");
            fs::write(&path, name.as_bytes()).unwrap();
            path
        })
        .collect();
    let mut ui = Ui::from_launch(launch(Action::Add, paths.clone()), prefs()).unwrap();
    settle(&mut ui);
    let d = ui.dialogs.last().unwrap();
    assert!(matches!(&d.sheet, Sheet::Add { sources } if sources == &paths));
    let input = d.binding.external.as_ref().unwrap();
    assert_eq!(input.paths(), paths);
    assert_eq!(input.names(), ["z-first/same.txt", "a-second/same.txt"]);
    assert!(d.binding.source.is_none());
    assert!(!d.fields.iter().any(|f| f.id == "background"));
    assert_eq!(d.index("delete_sources"), 0);
    fs::write(&paths[0], b"changed synthetic source").unwrap();
    assert!(input.verify(&Control::default()).is_err());
    assert!(!ui.busy());
}

#[test]
fn quick_add_is_a_confirmable_same_name_zip_and_keeps_all_sources() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("first.txt");
    let directory = root.path().join("folder.with.dot");
    let already_zip = archive(root.path(), "wrapped.zip");
    fs::write(&file, b"synthetic").unwrap();
    fs::create_dir(&directory).unwrap();
    for (paths, name) in [
        (vec![file.clone(), directory.clone()], "first.zip"),
        (vec![directory.clone()], "folder.with.dot.zip"),
        (vec![already_zip], "wrapped.zip.zip"),
    ] {
        let settings = Preferences {
            format: Format::Seven,
            volume: Some(1024),
            default_preset: Some("other".into()),
            presets: vec![Preset {
                name: "other".into(),
                format: Format::Seven,
                exclude: vec!["*".into()],
                ..Default::default()
            }],
            ..prefs()
        };
        let mut ui = Ui::from_launch(launch(Action::Quick, paths.clone()), settings).unwrap();
        settle(&mut ui);
        match ui.review().unwrap() {
            Review::Add {
                sources,
                output,
                format,
                volume,
                ..
            } => {
                assert_eq!(sources, paths);
                assert_eq!(output, root.path().join(name));
                assert_eq!(format, Format::Zip);
                assert_eq!(volume, None);
                assert!(!output.exists());
            }
            _ => panic!("quick add must use the existing create form"),
        }
        assert_eq!(ui.prefs.format, Format::Seven);
        assert!(!ui.busy());
        assert_eq!(ui.dialogs.last().unwrap().index("delete_sources"), 0);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn special_characters_are_paths_and_never_a_list_separator() {
    let root = tempfile::tempdir().unwrap();
    let paths: Vec<_> = ["line\nbreak", "colon:folder", "100% = folder"]
        .into_iter()
        .map(|name| {
            let path = root.path().join(name);
            fs::create_dir(&path).unwrap();
            path
        })
        .collect();
    let mut ui = Ui::from_launch(launch(Action::Open, paths.clone()), prefs()).unwrap();
    for expected in paths {
        settle(&mut ui);
        assert_eq!(ui.browser.place().source, expected);
        ui.tab_command(Cmd::NextTab);
    }
    let mut ui = browser(root.path());
    for name in ["bad\nsource.txt", "bad:source.txt"] {
        let path = root.path().join(name);
        fs::write(&path, b"synthetic").unwrap();
        let before = state(&ui);
        assert!(ui.open_launch(launch(Action::Add, vec![path])).is_err());
        assert_eq!(state(&ui), before);
    }
}
