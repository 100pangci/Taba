use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use taba_core::*;

fn setup() -> tempfile::TempDir {
    tempfile::tempdir_in(std::env::temp_dir()).unwrap()
}

fn control() -> Control {
    Control::default()
}

fn read_dir(path: &Path) -> Arc<Catalog> {
    Catalog::read(path, None, &control()).unwrap()
}

fn view_for(cat: Arc<Catalog>, place: Place, filter: Option<Filter>, sort: Sort) -> View {
    View::read(cat, Location { place, filter }, sort, &control()).unwrap()
}

fn make_archive(root: &Path, name: &str, files: &[(&str, &[u8])]) -> PathBuf {
    let archive = root.join(name);
    let entries = files
        .iter()
        .map(|(path, data)| (path.as_bytes(), *data))
        .collect::<Vec<_>>();
    stored_zip(&archive, &entries, 1 << 11);
    archive
}

fn raw_stored_zip(path: &Path, entries: &[(&[u8], &[u8])]) {
    stored_zip(path, entries, 0);
}

fn stored_zip(path: &Path, entries: &[(&[u8], &[u8])], flags: u16) {
    let mut bytes = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = bytes.len() as u32;
        let crc = crc32fast::hash(data);
        let size = data.len() as u32;
        bytes.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        bytes.extend_from_slice(&20u16.to_le_bytes());
        bytes.extend_from_slice(&flags.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&crc.to_le_bytes());
        bytes.extend_from_slice(&size.to_le_bytes());
        bytes.extend_from_slice(&size.to_le_bytes());
        bytes.extend_from_slice(&(name.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(name);
        bytes.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&flags.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name);
    }
    let central_offset = bytes.len() as u32;
    bytes.extend_from_slice(&central);
    let central_size = central.len() as u32;
    bytes.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    bytes.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    bytes.extend_from_slice(&central_size.to_le_bytes());
    bytes.extend_from_slice(&central_offset.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    fs::write(path, bytes).unwrap();
}

fn ids(view: &View) -> Vec<&str> {
    view.order
        .iter()
        .map(|&index| view.catalog.rows[index].id.as_str())
        .collect()
}

#[test]
fn browser_clone_shares_catalog_order_and_positions() {
    let root = setup();
    fs::create_dir(root.path().join("子目录")).unwrap();
    fs::write(root.path().join("文件.txt"), b"x").unwrap();
    let cat = read_dir(root.path());
    let view = view_for(cat.clone(), Place::disk(root.path()), None, Sort::default());
    let mut browser = Browser::default();
    browser.install(view, Travel::Visit, None);
    browser.pos.cursor = 2;
    let twin = browser.clone();
    assert!(Arc::ptr_eq(&browser.view.catalog, &twin.view.catalog));
    assert!(Arc::ptr_eq(&browser.view.order, &twin.view.order));
    assert_eq!(browser.view.pos("文件.txt"), twin.view.pos("文件.txt"));
    assert_eq!(twin.pos.cursor, 2);
}

#[test]
fn plain_glob_and_regex_filters_keep_natural_order_and_report_bad_input() {
    let root = setup();
    let zip = make_archive(
        root.path(),
        "筛选.zip",
        &[
            ("CAT/设备.CAT", b"cat"),
            ("INF/设备.inf", b"inf"),
            ("INF/其它.txt", b"txt"),
            ("INF/说明10.txt", b"10"),
            ("INF/说明2.txt", b"2"),
        ],
    );
    let cat = Catalog::navigate(&Place::disk(&zip), None, None, &control()).unwrap();
    let filter = |query: &str, recursive: bool| Filter {
        query: query.into(),
        recursive,
    };
    let plain = view_for(
        cat.clone(),
        Place::disk(&zip),
        Some(filter("设备", true)),
        Sort::default(),
    );
    assert_eq!(ids(&plain), ["CAT/设备.CAT", "INF/设备.inf"]);

    let globs = view_for(
        cat.clone(),
        Place::disk(&zip),
        Some(filter("glob:*.inf;*.cat", true)),
        Sort::default(),
    );
    assert_eq!(ids(&globs), ["CAT/设备.CAT", "INF/设备.inf"]);

    let braces = view_for(
        cat.clone(),
        Place::disk(&zip),
        Some(filter("glob:*.{cat,inf}", true)),
        Sort::default(),
    );
    assert_eq!(ids(&braces), ["CAT/设备.CAT", "INF/设备.inf"]);

    let regex = view_for(
        cat.clone(),
        Place::disk(&zip),
        Some(filter(r"re:^说明(2|10)\.txt$", true)),
        Sort::default(),
    );
    assert_eq!(ids(&regex), ["INF/说明2.txt", "INF/说明10.txt"]);

    let natural = view_for(
        cat.clone(),
        Place::disk(&zip),
        Some(filter("glob:说明*.txt", true)),
        Sort::default(),
    );
    assert_eq!(ids(&natural), ["INF/说明2.txt", "INF/说明10.txt"]);

    for query in ["glob:[abc", "glob:*.cat,", "re:("] {
        let loc = Location {
            place: Place::disk(&zip),
            filter: Some(filter(query, true)),
        };
        let error = View::read(cat.clone(), loc, Sort::default(), &control())
            .err()
            .unwrap();
        assert_eq!(error.code, Code::InvalidOption, "{query}");
        assert!(!error.message.is_empty());
    }
    let loc = Location {
        place: Place::disk(&zip),
        filter: Some(filter("re:(a{1000}){1000}", true)),
    };
    let error = View::read(cat, loc, Sort::default(), &control())
        .err()
        .unwrap();
    assert!(matches!(error.code, Code::Limit | Code::InvalidOption));
}

#[test]
fn locate_prefix_is_one_based_case_insensitive_and_cjk_safe() {
    let root = setup();
    for name in ["Alpha", "beta", "中文.txt", "资料10", "资料2"] {
        fs::write(root.path().join(name), b"x").unwrap();
    }
    let cat = read_dir(root.path());
    let view = view_for(cat, Place::disk(root.path()), None, Sort::default());
    let mut browser = Browser::default();
    browser.install(view, Travel::Visit, None);
    let alpha = browser.view.pos("Alpha").unwrap();
    assert_eq!(browser.locate_prefix("aL"), Some(alpha));
    let cjk = browser.view.pos("中文.txt").unwrap();
    assert_eq!(browser.locate_prefix("中"), Some(cjk));
    let two = browser.view.pos("资料2").unwrap();
    assert_eq!(browser.locate_prefix("资料"), Some(two));
    assert_eq!(browser.locate_prefix(""), None);
    assert_eq!(browser.locate_prefix("不存在"), None);
}

#[test]
fn manual_decoder_rejects_casefolded_name_byte_collision() {
    let root = setup();
    let zip = root.path().join("碰撞.zip");
    stored_zip(
        &zip,
        &[
            (b"ss.txt", b"ascii"),
            (&[0xE1, b'.', b't', b'x', b't'], b"cp437"),
        ],
        0,
    );
    let archive = Arc::new(list(&zip, None, &control()).unwrap());
    let error = archive.zip_names("cp437", &control()).unwrap_err();
    assert_eq!(error.code, Code::Ambiguous);
}

#[test]
fn serde_location_is_backward_compatible_without_chain() {
    let place: Place = serde_json::from_str(r#"{"source":"/tmp/a.zip","base":""}"#).unwrap();
    assert!(place.chain.is_empty());
    let location: Location = serde_json::from_str(
        r#"{"place":{"source":"/tmp/a.zip","base":"Dir"},"filter":{"query":"x","recursive":true}}"#,
    )
    .unwrap();
    let encoded = serde_json::to_string(&location).unwrap();
    let decoded: Location = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, location);
    assert_eq!(decoded.filter.unwrap().query, "x");
}

#[test]
fn completion_and_tree_cover_disk_archives_nested_paths_cancel_and_limits() {
    let root = setup();
    let disk = root.path().join("磁盘");
    fs::create_dir_all(disk.join("Alpha")).unwrap();
    fs::create_dir_all(disk.join("Alpine")).unwrap();
    make_archive(
        root.path(),
        "套件.zip",
        &[
            ("Docs/说明.txt", b"note"),
            ("Drivers/x64/a.inf", b"inf"),
            ("Drivers/arm64/a.inf", b"inf"),
        ],
    );
    let inner = make_archive(
        root.path(),
        "inner.zip",
        &[("Sub/file.txt", b"x"), ("Alpha/a.txt", b"x")],
    );
    let nested = root.path().join("外层.zip");
    create(
        &nested,
        &[inner],
        &CreateOptions {
            format: Format::Zip,
            ..Default::default()
        },
        &control(),
    )
    .unwrap();

    let disk_cat = read_dir(&disk);
    let disk_alpha = format!("{}/Al", disk.display());
    let completed = complete_address(&disk_alpha, &disk_cat, &control()).unwrap();
    assert_eq!(
        completed,
        [
            format!("{}/Alpha", disk.display()),
            format!("{}/Alpine", disk.display())
        ]
    );
    assert_eq!(
        tree_children(&Place::disk(&disk), &disk_cat, &control())
            .unwrap()
            .into_iter()
            .map(|p| p.source)
            .collect::<Vec<_>>(),
        [disk.join("Alpha"), disk.join("Alpine")]
    );

    let outer = Catalog::navigate(&Place::disk(&nested), None, None, &control()).unwrap();
    let prefix = format!("{} » \\inn", nested.display());
    let completed = complete_address(&prefix, &outer, &control()).unwrap();
    assert_eq!(
        completed,
        [format!("{} » \\inner.zip » \\", nested.display())]
    );
    let nested_input = format!("{} » \\inner.zip » \\Al", nested.display());
    let completed = complete_address(&nested_input, &outer, &control()).unwrap();
    assert_eq!(
        completed,
        [format!("{} » \\inner.zip » \\Alpha", nested.display())]
    );
    assert_eq!(
        complete_address(
            &format!("{} » \\Docs\\说", nested.display()),
            &outer,
            &control()
        )
        .unwrap(),
        Vec::<String>::new()
    );

    let cat = Catalog::navigate(&Place::disk(&nested), None, None, &control()).unwrap();
    let nested_place = Place {
        source: nested.clone(),
        chain: vec!["inner.zip".into()],
        base: String::new(),
    };
    let children = tree_children(&nested_place, &cat, &control()).unwrap();
    assert_eq!(
        children.iter().map(|p| p.base.as_str()).collect::<Vec<_>>(),
        ["Alpha", "Sub"]
    );

    let deepest = make_archive(root.path(), "deepest.zip", &[("Deep/leaf.txt", b"deep")]);
    let middle = root.path().join("middle.zip");
    create(
        &middle,
        &[deepest],
        &CreateOptions {
            format: Format::Zip,
            ..Default::default()
        },
        &control(),
    )
    .unwrap();
    let deepest_outer = root.path().join("deepest-outer.zip");
    create(
        &deepest_outer,
        &[middle],
        &CreateOptions {
            format: Format::Zip,
            ..Default::default()
        },
        &control(),
    )
    .unwrap();
    let deep_place = Place {
        source: deepest_outer.clone(),
        chain: vec!["middle.zip".into(), "deepest.zip".into()],
        base: String::new(),
    };
    let root_cat = Catalog::navigate(&Place::disk(&deepest_outer), None, None, &control()).unwrap();
    let deep_cat = Catalog::navigate(&deep_place, None, None, &control()).unwrap();
    let deep_input = format!(
        "{} » \\middle.zip » \\deepest.zip » \\De",
        deepest_outer.display()
    );
    assert_eq!(
        complete_address(&deep_input, &deep_cat, &control()).unwrap(),
        [format!(
            "{} » \\middle.zip » \\deepest.zip » \\Deep",
            deepest_outer.display()
        )]
    );
    assert_eq!(
        tree_children(&deep_place, &root_cat, &control())
            .unwrap()
            .into_iter()
            .map(|p| p.base)
            .collect::<Vec<_>>(),
        ["Deep"]
    );

    let cancelled = Control::default();
    cancelled.cancel();
    assert_eq!(
        complete_address(&disk_alpha, &disk_cat, &cancelled)
            .unwrap_err()
            .code,
        Code::Cancelled
    );
    assert_eq!(
        tree_children(&Place::disk(&disk), &disk_cat, &cancelled)
            .unwrap_err()
            .code,
        Code::Cancelled
    );

    for index in 0..(ADDRESS_COMPLETION_LIMIT + 20) {
        fs::create_dir(disk.join(format!("Many{index:03}"))).unwrap();
    }
    let many = read_dir(&disk);
    let all = complete_address(&format!("{}/Many", disk.display()), &many, &control()).unwrap();
    assert_eq!(all.len(), ADDRESS_COMPLETION_LIMIT);
    assert_eq!(all[0], format!("{}/Many000", disk.display()));
    let tree = tree_children(&Place::disk(&disk), &many, &control()).unwrap();
    assert!(tree.len() <= TREE_CHILDREN_LIMIT);

    fs::create_dir(disk.join("版本2")).unwrap();
    fs::create_dir(disk.join("版本10")).unwrap();
    let natural = read_dir(&disk);
    assert_eq!(
        complete_address(&format!("{}/版本", disk.display()), &natural, &control()).unwrap(),
        [
            format!("{}/版本2", disk.display()),
            format!("{}/版本10", disk.display())
        ]
    );
}

#[test]
fn disappeared_directory_is_reported_without_reusing_stale_catalog() {
    let root = setup();
    let gone = root.path().join("gone");
    fs::create_dir(&gone).unwrap();
    fs::write(gone.join("x.txt"), b"x").unwrap();
    let cached = read_dir(&gone);
    fs::remove_dir_all(&gone).unwrap();
    let error = Catalog::navigate(&Place::disk(&gone), Some(cached), None, &control())
        .err()
        .unwrap();
    assert_eq!(error.code, Code::NotFound);
    let error = tree_children(&Place::disk(&gone), &read_dir(root.path()), &control()).unwrap_err();
    assert_eq!(error.code, Code::NotFound);
}

#[test]
fn manual_encoding_is_remembered_preserved_on_refresh_and_bound_to_package_identity() {
    let root = setup();
    let zip = root.path().join("编码.zip");
    raw_stored_zip(
        &zip,
        &[(b"\xd6\xd0\xce\xc4/f.txt", b"a"), (b"\xce\xc4/g.txt", b"b")],
    );
    let auto = Catalog::navigate(&Place::disk(&zip), None, None, &control()).unwrap();
    let decoded = auto
        .archive
        .as_ref()
        .unwrap()
        .clone()
        .zip_names("gbk", &control())
        .unwrap();
    let decoded = Catalog::from_archive(decoded, &control()).unwrap();
    let place = Place {
        source: zip.clone(),
        chain: Vec::new(),
        base: String::new(),
    };
    let decoded_view = view_for(
        decoded.clone(),
        place.clone(),
        Some(Filter {
            query: "txt".into(),
            recursive: true,
        }),
        Sort::default(),
    );
    assert!(decoded_view.pos("中文/f.txt").is_some());
    let mut browser = Browser::default();
    browser.install_decoded(decoded_view);
    browser.cursor(browser.view.pos("中文/f.txt").unwrap(), false);
    browser.toggle(browser.pos.cursor);
    let remembered = browser.encodings_for(&place);
    assert_eq!(remembered, ["gbk"]);

    let auto_view = view_for(
        auto.clone(),
        place.clone(),
        Some(Filter {
            query: "txt".into(),
            recursive: true,
        }),
        Sort::default(),
    );
    browser.install(auto_view, Travel::Refresh, None);
    assert!(browser.view.pos("中文/f.txt").is_some());
    assert!(browser.pos.marked.contains("中文/f.txt"));

    let stale_plan = browser.encoding_plan(&place);
    let plan = browser.encoding_plan(&place);
    let fresh = Catalog::navigate_encoded(&place, None, None, &plan, &control()).unwrap();
    assert!(fresh.rows.iter().any(|row| row.id == "中文/f.txt"));

    raw_stored_zip(&zip, &[(b"\xd6\xd0\xce\xc4/new.txt", b"new")]);
    let skipped = Catalog::navigate_encoded(&place, None, None, &stale_plan, &control()).unwrap();
    assert!(!skipped.rows.iter().any(|row| row.id == "中文/new.txt"));
    let replacement = Catalog::navigate(&place, None, None, &control()).unwrap();
    let replacement = view_for(
        replacement,
        place.clone(),
        Some(Filter {
            query: "txt".into(),
            recursive: true,
        }),
        Sort::default(),
    );
    browser.install(replacement, Travel::Refresh, None);
    assert!(browser.pos.marked.is_empty());
    assert!(
        !browser
            .view
            .catalog
            .rows
            .iter()
            .any(|row| row.id == "中文/f.txt")
    );
    assert!(
        browser
            .view
            .catalog
            .rows
            .iter()
            .any(|row| row.id.ends_with("/new.txt"))
    );

    let mut restored = Browser::default();
    restored.remember_encodings(&place, vec!["gbk".into()]);
    assert_eq!(restored.encodings_for(&place), ["gbk"]);
    restored.remember_encodings(&place, vec!["auto".into()]);
    assert!(restored.encodings_for(&place).is_empty());
}

#[test]
fn filters_and_children_handle_same_names_and_reject_external_archive_swap() {
    let root = setup();
    let zip = root.path().join("同名目录.zip");
    raw_stored_zip(
        &zip,
        &[
            (b"CAT/Alpha/same.inf", b"1"),
            (b"CAT/Beta/same.inf", b"2"),
            (b"INF/Alpha/same.cat", b"3"),
            (b"INF/Beta/same.cat", b"4"),
            (b"Docs/Common/x.txt", b"5"),
            (b"Other/Common/y.txt", b"6"),
        ],
    );
    let cat = Catalog::navigate(&Place::disk(&zip), None, None, &control()).unwrap();
    let filtered = view_for(
        cat.clone(),
        Place::disk(&zip),
        Some(Filter {
            query: "glob:*.inf;*.cat".into(),
            recursive: true,
        }),
        Sort::default(),
    );
    assert_eq!(
        ids(&filtered),
        [
            "INF/Alpha/same.cat",
            "INF/Beta/same.cat",
            "CAT/Alpha/same.inf",
            "CAT/Beta/same.inf"
        ]
    );

    let base_place = |base: &str| Place {
        source: zip.clone(),
        chain: Vec::new(),
        base: base.into(),
    };
    assert_eq!(
        tree_children(&base_place("Docs"), &cat, &control())
            .unwrap()
            .into_iter()
            .map(|p| p.base)
            .collect::<Vec<_>>(),
        ["Docs/Common"]
    );
    assert_eq!(
        tree_children(&base_place("Other"), &cat, &control())
            .unwrap()
            .into_iter()
            .map(|p| p.base)
            .collect::<Vec<_>>(),
        ["Other/Common"]
    );
    assert_eq!(
        complete_address(&format!("{} » \\Docs\\Co", zip.display()), &cat, &control()).unwrap(),
        [format!("{} » \\Docs\\Common", zip.display())]
    );
    assert_eq!(
        complete_address(
            &format!("{} » \\Other\\Co", zip.display()),
            &cat,
            &control()
        )
        .unwrap(),
        [format!("{} » \\Other\\Common", zip.display())]
    );

    fs::remove_file(&zip).unwrap();
    raw_stored_zip(&zip, &[(b"New/Only.txt", b"replacement")]);
    assert_eq!(
        complete_address(&format!("{} » \\Ca", zip.display()), &cat, &control())
            .unwrap_err()
            .code,
        Code::Changed
    );
    assert_eq!(
        tree_children(&Place::disk(&zip), &cat, &control())
            .unwrap_err()
            .code,
        Code::Changed
    );

    let fresh = Catalog::navigate(&Place::disk(&zip), None, None, &control()).unwrap();
    assert_eq!(
        complete_address(&format!("{} » \\Ne", zip.display()), &fresh, &control()).unwrap(),
        [format!("{} » \\New", zip.display())]
    );
    assert_eq!(
        tree_children(&Place::disk(&zip), &fresh, &control())
            .unwrap()
            .into_iter()
            .map(|p| p.base)
            .collect::<Vec<_>>(),
        ["New"]
    );
}

#[test]
fn disk_root_replacement_clears_history_and_encoding_memory() {
    let root = setup();
    let disk = root.path().join("disk");
    let sub = disk.join("子目录");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join("old.txt"), b"old").unwrap();

    let mut browser = Browser::default();
    let first = read_dir(&disk);
    browser.install(
        view_for(first, Place::disk(&disk), None, Sort::default()),
        Travel::Visit,
        None,
    );
    let sub_catalog = read_dir(&sub);
    browser.install(
        view_for(sub_catalog, Place::disk(&sub), None, Sort::default()),
        Travel::Visit,
        None,
    );
    let nested_archive = Place {
        source: disk.join("archives/nested.zip"),
        chain: Vec::new(),
        base: String::new(),
    };
    browser.remember_encodings(&nested_archive, vec!["gbk".into()]);
    assert!(browser.has_history());
    assert_eq!(browser.encodings_for(&nested_archive), ["gbk"]);

    fs::rename(&disk, root.path().join("old-disk")).unwrap();
    fs::create_dir(&disk).unwrap();
    fs::write(disk.join("fresh.txt"), b"fresh").unwrap();
    let replacement = read_dir(&disk);
    browser.install(
        view_for(replacement, Place::disk(&disk), None, Sort::default()),
        Travel::Refresh,
        None,
    );

    assert!(browser.back.is_empty());
    assert!(browser.forward.is_empty());
    assert!(!browser.has_history());
    assert!(browser.encodings_for(&nested_archive).is_empty());
    assert!(browser.view.pos("fresh.txt").is_some());
    assert!(browser.view.pos("子目录").is_none());
}

#[test]
fn refresh_preserves_decoded_catalog_and_applies_new_filter_and_sort() {
    let root = setup();
    let zip = root.path().join("刷新.zip");
    raw_stored_zip(
        &zip,
        &[
            (b"\xce\xc4\xbc\xfe/a.txt", b"123"),
            (b"\xd6\xd0\xce\xc4/b.txt", b"12345"),
        ],
    );
    let auto = Catalog::navigate(&Place::disk(&zip), None, None, &control()).unwrap();
    let decoded = auto
        .archive
        .as_ref()
        .unwrap()
        .clone()
        .zip_names("gbk", &control())
        .unwrap();
    let decoded = Catalog::from_archive(decoded, &control()).unwrap();
    let place = Place::disk(&zip);
    let initial_filter = Filter {
        query: "txt".into(),
        recursive: true,
    };
    let decoded_view = view_for(
        decoded.clone(),
        place.clone(),
        Some(initial_filter.clone()),
        Sort::default(),
    );
    let mut browser = Browser::default();
    browser.install_decoded(decoded_view);

    let new_filter = Filter {
        query: "文件".into(),
        recursive: true,
    };
    let new_sort = Sort {
        column: Column::Size,
        reverse: true,
    };
    let automatic = view_for(
        auto.clone(),
        place.clone(),
        Some(new_filter.clone()),
        new_sort,
    );
    assert!(automatic.order.is_empty());
    let refresh = |browser: &Browser, filter| {
        let plan = browser.encoding_plan(&place);
        let cat = Catalog::navigate_encoded(
            &place,
            Some(browser.view.catalog.clone()),
            None,
            &plan,
            &control(),
        )
        .unwrap();
        view_for(cat, place.clone(), Some(filter), new_sort)
    };
    let incoming = refresh(&browser, new_filter);
    browser.install(incoming, Travel::Refresh, None);
    assert!(Arc::ptr_eq(&browser.view.catalog, &decoded));
    assert_eq!(ids(&browser.view), ["文件"]);
    assert_eq!(browser.view.sort, new_sort);

    let all_txt = Filter {
        query: "txt".into(),
        recursive: true,
    };
    let incoming = refresh(&browser, all_txt);
    browser.install(incoming, Travel::Refresh, None);
    assert!(Arc::ptr_eq(&browser.view.catalog, &decoded));
    assert_eq!(ids(&browser.view), ["中文/b.txt", "文件/a.txt"]);
    assert_eq!(browser.view.sort, new_sort);
}

#[test]
fn manual_encoding_refresh_can_fall_back_to_auto_and_remember_nested_layers() {
    let root = setup();
    let zip = root.path().join("回退.zip");
    raw_stored_zip(&zip, &[(b"\xce\xc4\xbc\xfe/f.txt", b"file")]);
    let auto = Catalog::navigate(&Place::disk(&zip), None, None, &control()).unwrap();
    let decoded = auto
        .archive
        .as_ref()
        .unwrap()
        .clone()
        .zip_names("gbk", &control())
        .unwrap();
    let decoded = Catalog::from_archive(decoded, &control()).unwrap();
    let place = Place::disk(&zip);
    let filter = Filter {
        query: "txt".into(),
        recursive: true,
    };
    let auto_view = view_for(auto, place.clone(), Some(filter.clone()), Sort::default());
    let decoded_view = view_for(decoded, place.clone(), Some(filter), Sort::default());

    let mut browser = Browser::default();
    browser.install_decoded(decoded_view);
    browser.cursor(browser.view.pos("文件/f.txt").unwrap(), false);
    browser.toggle(browser.pos.cursor);
    browser.install(auto_view.clone(), Travel::Refresh, None);
    assert!(browser.view.pos("文件/f.txt").is_some());
    assert!(browser.pos.marked.contains("文件/f.txt"));

    browser.install_decoded(auto_view);
    assert_eq!(browser.archive().unwrap().zip_encoding(), "auto");
    assert!(browser.encodings_for(&place).is_empty());
    assert!(browser.view.pos("文件/f.txt").is_none());
    assert!(browser.pos.marked.is_empty());

    let nested = Place {
        source: zip,
        chain: vec!["outer.zip".into(), "inner.zip".into()],
        base: String::new(),
    };
    let mut remembered = Browser::default();
    remembered.remember_encodings(&nested, vec!["gbk".into(), "cp437".into(), "cp932".into()]);
    remembered.remember_encoding(&nested, "utf-8").unwrap();
    assert_eq!(remembered.encodings_for(&nested), ["gbk", "cp437", "utf-8"]);
    remembered.remember_encoding(&nested, "auto").unwrap();
    assert_eq!(remembered.encodings_for(&nested), ["gbk", "cp437", "auto"]);
    assert_eq!(
        remembered
            .remember_encoding(&nested, "not-an-encoding")
            .unwrap_err()
            .code,
        Code::InvalidOption
    );
}

#[test]
fn locate_prefix_handles_many_names_sharing_one_prefix() {
    let root = setup();
    let zip = root.path().join("many-prefix.zip");
    let names = (0..20_000)
        .map(|index| format!("shared-prefix-{index:05}.txt"))
        .collect::<Vec<_>>();
    let entries = names
        .iter()
        .map(|name| (name.as_bytes(), b"".as_slice()))
        .collect::<Vec<_>>();
    raw_stored_zip(&zip, &entries);
    let cat = Catalog::navigate(&Place::disk(&zip), None, None, &control()).unwrap();
    let view = view_for(cat, Place::disk(&zip), None, Sort::default());
    let mut browser = Browser::default();
    browser.install(view, Travel::Visit, None);
    let expected = browser.view.pos("shared-prefix-00000.txt").unwrap();

    let started = Instant::now();
    for _ in 0..2_000 {
        assert_eq!(browser.locate_prefix("shared-prefix-"), Some(expected));
    }
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "shared-prefix lookup should not scan the full range"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn source_snapshot_rejects_replaced_disk_root_with_same_file_inode() {
    use std::os::unix::fs::MetadataExt;

    let root = setup();
    let disk = root.path().join("disk");
    let other = root.path().join("other");
    fs::create_dir(&disk).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(disk.join("selected.txt"), b"same").unwrap();
    fs::hard_link(disk.join("selected.txt"), other.join("selected.txt")).unwrap();

    let cat = read_dir(&disk);
    let view = view_for(cat, Place::disk(&disk), None, Sort::default());
    let mut browser = Browser::default();
    browser.install(view, Travel::Visit, None);
    let snapshot = browser.snapshot(true).unwrap();
    snapshot.verify(&control()).unwrap();
    let before = fs::metadata(disk.join("selected.txt")).unwrap().ino();

    fs::rename(&disk, root.path().join("moved-disk")).unwrap();
    fs::rename(&other, &disk).unwrap();
    assert_eq!(
        before,
        fs::metadata(disk.join("selected.txt")).unwrap().ino()
    );
    assert_eq!(snapshot.verify(&control()).unwrap_err().code, Code::Changed);
}

#[test]
fn source_snapshot_allows_unselected_sibling_changes() {
    let root = setup();
    let disk = root.path().join("stable");
    fs::create_dir(&disk).unwrap();
    fs::write(disk.join("selected.txt"), b"selected").unwrap();
    let cat = read_dir(&disk);
    let view = view_for(cat, Place::disk(&disk), None, Sort::default());
    let mut browser = Browser::default();
    browser.install(view, Travel::Visit, None);
    let snapshot = browser.snapshot(true).unwrap();

    fs::write(disk.join("unselected.txt"), b"new").unwrap();
    snapshot.verify(&control()).unwrap();
    fs::remove_file(disk.join("unselected.txt")).unwrap();
    snapshot.verify(&control()).unwrap();
}

#[test]
fn layered_manual_encodings_reuse_the_decoded_cache_when_climbing() {
    let root = setup();
    let inner = root.path().join("inner.zip");
    raw_stored_zip(&inner, &[(b"\xce\xc4\xbc\xfe/g.txt", b"inner")]);
    let inner_bytes = fs::read(&inner).unwrap();
    let outer = root.path().join("outer.zip");
    raw_stored_zip(
        &outer,
        &[
            (b"inner.zip", inner_bytes.as_slice()),
            (b"\xd6\xd0\xce\xc4/root.txt", b"root"),
        ],
    );
    let root_place = Place::disk(&outer);
    let nested_place = Place {
        source: outer,
        chain: vec!["inner.zip".into()],
        base: String::new(),
    };
    let mut remembered = Browser::default();
    remembered.remember_encodings(&root_place, vec!["gbk".into()]);
    remembered.remember_encodings(&nested_place, vec!["gbk".into(), "cp437".into()]);
    let root_plan = remembered.encoding_plan(&root_place);
    let nested_plan = remembered.encoding_plan(&nested_place);

    let nested =
        Catalog::navigate_encoded(&nested_place, None, None, &nested_plan, &control()).unwrap();
    assert_eq!(nested.archive.as_ref().unwrap().zip_encoding(), "cp437");
    let parent = Catalog::navigate(&root_place, Some(nested.clone()), None, &control()).unwrap();
    assert_eq!(parent.archive.as_ref().unwrap().zip_encoding(), "gbk");

    let climbed =
        Catalog::navigate_encoded(&root_place, Some(nested), None, &root_plan, &control()).unwrap();
    assert!(Arc::ptr_eq(
        climbed.archive.as_ref().unwrap(),
        parent.archive.as_ref().unwrap()
    ));
    assert!(climbed.rows.iter().any(|row| row.id == "中文/root.txt"));
}

#[test]
fn only_a_verified_publication_can_carry_navigation_decoders_to_a_new_version() {
    let root = setup();
    let zip = root.path().join("named.zip");
    raw_stored_zip(
        &zip,
        &[(b"\xd6\xd0\xce\xc4.txt", b"body"), (b"old.txt", b"other")],
    );
    let c = control();
    let archive = Arc::new(list(&zip, None, &c).unwrap())
        .zip_names("gbk", &c)
        .unwrap();
    let place = Place::disk(&zip);
    let mut browser = Browser::default();
    browser.install_decoded(view_for(
        Catalog::from_archive(archive.clone(), &c).unwrap(),
        place.clone(),
        None,
        Sort::default(),
    ));
    browser.cursor(browser.view.pos("中文.txt").unwrap(), false);
    browser.toggle(browser.pos.cursor);
    let report = ArchiveChange::rename(&archive, "old.txt", "new.txt", &c)
        .unwrap()
        .commit(&archive, &c)
        .unwrap();
    assert!(
        !serde_json::to_string(&report)
            .unwrap()
            .contains("publication")
    );
    let next = |browser: &Browser| {
        Catalog::navigate_encoded(&place, None, None, &browser.encoding_plan(&place), &c).unwrap()
    };
    assert_eq!(
        next(&browser).archive.as_ref().unwrap().zip_encoding(),
        "auto"
    );
    browser.accept_publications(&report);
    let current = next(&browser);
    assert_eq!(current.archive.as_ref().unwrap().zip_encoding(), "gbk");
    browser.install(
        view_for(current, place.clone(), None, Sort::default()),
        Travel::Refresh,
        None,
    );
    assert_eq!(browser.row().unwrap().id, "中文.txt");
    assert!(browser.pos.marked.is_empty());
    assert!(browser.view.pos("new.txt").is_some());
    // An identical external replacement must not inherit even a real receipt.
    let copy = root.path().join("another.zip");
    fs::copy(&zip, &copy).unwrap();
    fs::rename(&zip, root.path().join("previous.zip")).unwrap();
    fs::rename(copy, &zip).unwrap();
    browser.accept_publications(&report);
    assert_eq!(
        next(&browser).archive.as_ref().unwrap().zip_encoding(),
        "auto"
    );
}

#[test]
fn cancelled_navigation_stops_before_probing_fresh_and_cached_locations() {
    let root = setup();
    let place = Place::disk(root.path().to_path_buf());
    let known = read_dir(root.path());
    let cancelled = control();
    cancelled.cancel();
    for cached in [Some(known), None] {
        let error = Catalog::navigate(&place, cached, None, &cancelled)
            .err()
            .expect("a cancelled request must not return the listing");
        assert_eq!(error.code, Code::Cancelled);
    }
    let missing = root.path().join("removed");
    let error = Catalog::read(&missing, None, &cancelled).err().unwrap();
    assert_eq!(error.code, Code::Cancelled);
    assert_eq!(
        Catalog::read(&missing, None, &control())
            .err()
            .unwrap()
            .code,
        Code::NotFound
    );
    assert!(Catalog::navigate(&place, None, None, &control()).is_ok());
}

#[test]
fn reversed_groups_match_fresh_sort_positions_and_prefixes() {
    let root = setup();
    let zip = make_archive(
        root.path(),
        "order.zip",
        &[
            ("foo/A10.txt", b"x"),
            ("foo/a02.txt", b"x"),
            ("foo/a2.txt", b"yy"),
            ("foo/子/a2.txt", b"x"),
            ("foo/文書/e\u{301}", b""),
            ("foobar/a2.txt", b"x"),
        ],
    );
    let cat = read_dir(&zip);
    let mut place = Place::disk(&zip);
    place.base = "foo".into();
    for recursive in [true, false] {
        let loc = Location {
            place: place.clone(),
            filter: Some(Filter {
                query: "re:.".into(),
                recursive,
            }),
        };
        for column in COLUMNS {
            let mut sort = Sort {
                column,
                reverse: false,
            };
            let mut v = View::read(cat.clone(), loc.clone(), sort, &control()).unwrap();
            assert_eq!(v.files, if recursive { 5 } else { 3 });
            assert_eq!(v.dirs, 2);
            for reverse in [true, false] {
                sort.reverse = reverse;
                let expected = View::read(cat.clone(), loc.clone(), sort, &control()).unwrap();
                v = View::read_reusing(cat.clone(), loc.clone(), sort, &control(), Some(&v))
                    .unwrap();
                assert_eq!(ids(&v), ids(&expected));
                for (i, id) in ids(&v).iter().enumerate() {
                    assert_eq!(v.pos(id), Some(i + 1));
                    assert!(id.starts_with("foo/"));
                }
                for query in ["a", "A2", "文", "子", "e", "absent"] {
                    assert_eq!(v.locate_prefix(query), expected.locate_prefix(query));
                }
                assert_eq!(v.bytes, expected.bytes);
            }
            let cancelled = control();
            cancelled.cancel();
            sort.reverse = true;
            assert!(
                matches!(View::read_reusing(cat.clone(),loc.clone(),sort,&cancelled,Some(&v)),Err(e) if e.code==Code::Cancelled)
            );
            let other = View::read_reusing(
                cat.clone(),
                Place::disk(&zip).into(),
                sort,
                &control(),
                Some(&v),
            )
            .unwrap();
            assert_eq!(other.dirs, 2);
            assert_eq!(other.files, 0);
        }
    }
}

#[test]
fn repeated_visits_bound_history_and_preserve_return_position() {
    let root = setup();
    let child = root.path().join("sub");
    fs::create_dir(&child).unwrap();
    let mut browser = Browser::default();
    let parent = view_for(
        read_dir(root.path()),
        Place::disk(root.path()),
        None,
        Sort::default(),
    );
    let sub = view_for(read_dir(&child), Place::disk(&child), None, Sort::default());
    for _ in 0..500 {
        browser.install(parent.clone(), Travel::Visit, None);
        browser.pos.cursor = 0;
        browser.install(sub.clone(), Travel::Visit, None);
    }
    assert_eq!(browser.back.len(), 128);
    browser.install(parent, Travel::Back, None);
    assert_eq!(browser.pos.cursor, 0);
    assert_eq!(browser.forward.len(), 1);
    browser.install(sub, Travel::Forward, None);
    assert_eq!(browser.back.len(), 128);
}
