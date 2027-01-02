use sha2::Digest;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::Arc,
};
use taba_core::*;

fn sandbox() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

type MemberMetadata = (
    bool,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    u32,
    Option<u32>,
);
fn entry_metadata(entry: &Entry) -> MemberMetadata {
    (
        entry.dir(),
        entry.size,
        entry.modified,
        entry.created.map(std::num::NonZeroU64::get),
        entry.accessed.map(std::num::NonZeroU64::get),
        entry.attributes,
        entry.crc,
    )
}

fn entry_paths(archive: &Archive) -> HashSet<&str> {
    archive
        .entries
        .iter()
        .map(|entry| entry.path.as_str())
        .collect()
}

fn read_at(bytes: &[u8], at: usize, width: usize) -> usize {
    match width {
        2 => u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap()) as usize,
        4 => u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize,
        _ => panic!("unsupported integer width"),
    }
}

fn write_u32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    zip_fixture(entries, false)
}

fn zip_extra(id: u16, body: &[u8]) -> Vec<u8> {
    let mut extra = Vec::new();
    extra.extend_from_slice(&id.to_le_bytes());
    extra.extend_from_slice(&(body.len() as u16).to_le_bytes());
    extra.extend_from_slice(body);
    extra
}

fn unicode_path_extra(name: &str) -> Vec<u8> {
    let mut body = vec![1];
    body.extend_from_slice(&crc32fast::hash(name.as_bytes()).to_le_bytes());
    body.extend_from_slice(name.as_bytes());
    zip_extra(0x7075, &body)
}

fn zip_fixture(entries: &[(&str, &[u8])], decorated: bool) -> Vec<u8> {
    let time = (6u16 << 11) | (7u16 << 5) | 4u16;
    let date = ((2021u16 - 1980) << 9) | (4u16 << 5) | 5u16;
    let mut output = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = output.len();
        let name_bytes = name.as_bytes();
        let crc = crc32fast::hash(data);
        let flags = if decorated { 0x808u16 } else { 0x800u16 };
        let mut extra = Vec::new();
        if decorated {
            extra.extend_from_slice(&zip_extra(0x7875, &[1, 2, 0xe8, 3, 2, 0xe9, 3]));
            extra.extend_from_slice(&unicode_path_extra(name));
        }
        let comment = if decorated {
            &b"member comment"[..]
        } else {
            &b""[..]
        };
        output.extend_from_slice(b"PK\x03\x04");
        output.extend_from_slice(&20u16.to_le_bytes());
        output.extend_from_slice(&flags.to_le_bytes());
        output.extend_from_slice(&0u16.to_le_bytes());
        output.extend_from_slice(&time.to_le_bytes());
        output.extend_from_slice(&date.to_le_bytes());
        output.extend_from_slice(&crc.to_le_bytes());
        output.extend_from_slice(&(data.len() as u32).to_le_bytes());
        output.extend_from_slice(&(data.len() as u32).to_le_bytes());
        output.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        output.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        output.extend_from_slice(name_bytes);
        output.extend_from_slice(&extra);
        output.extend_from_slice(data);
        if decorated {
            output.extend_from_slice(b"PK\x07\x08");
            output.extend_from_slice(&crc.to_le_bytes());
            output.extend_from_slice(&(data.len() as u32).to_le_bytes());
            output.extend_from_slice(&(data.len() as u32).to_le_bytes());
        }

        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&0x0314u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&flags.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&time.to_le_bytes());
        central.extend_from_slice(&date.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        central.extend_from_slice(&(comment.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&1u16.to_le_bytes());
        let attributes = if name.ends_with('/') {
            0x41ed0010u32
        } else {
            0x81a40020u32
        };
        central.extend_from_slice(&attributes.to_le_bytes());
        central.extend_from_slice(&(offset as u32).to_le_bytes());
        central.extend_from_slice(name_bytes);
        central.extend_from_slice(&extra);
        central.extend_from_slice(comment);
    }
    let directory_offset = output.len();
    output.extend_from_slice(&central);
    let count = entries.len() as u16;
    output.extend_from_slice(b"PK\x05\x06");
    output.extend_from_slice(&0u16.to_le_bytes());
    output.extend_from_slice(&0u16.to_le_bytes());
    output.extend_from_slice(&count.to_le_bytes());
    output.extend_from_slice(&count.to_le_bytes());
    output.extend_from_slice(&(central.len() as u32).to_le_bytes());
    output.extend_from_slice(&(directory_offset as u32).to_le_bytes());
    let comment = if decorated {
        &b"archive comment"[..]
    } else {
        &b""[..]
    };
    output.extend_from_slice(&(comment.len() as u16).to_le_bytes());
    output.extend_from_slice(comment);
    output
}

#[derive(Debug)]
struct ZipItem {
    name: Vec<u8>,
    flags: u16,
    method: u16,
    time: u16,
    date: u16,
    crc: u32,
    packed: u32,
    size: u32,
    external: u32,
    internal: u16,
    extra: Vec<u8>,
    comment: Vec<u8>,
    data: Vec<u8>,
    record: Vec<u8>,
}

fn zip_items(bytes: &[u8]) -> Vec<ZipItem> {
    let eocd = (0..=bytes.len() - 22)
        .rev()
        .find(|&i| &bytes[i..i + 4] == b"PK\x05\x06")
        .unwrap();
    let count = read_at(bytes, eocd + 10, 2);
    let start = read_at(bytes, eocd + 16, 4);
    let mut layouts = Vec::new();
    let mut position = start;
    for _ in 0..count {
        assert_eq!(&bytes[position..position + 4], b"PK\x01\x02");
        let flags = read_at(bytes, position + 8, 2) as u16;
        let name_len = read_at(bytes, position + 28, 2);
        let extra_len = read_at(bytes, position + 30, 2);
        let comment_len = read_at(bytes, position + 32, 2);
        let local = read_at(bytes, position + 42, 4);
        let name_start = position + 46;
        let extra_start = name_start + name_len;
        let comment_start = extra_start + extra_len;
        layouts.push((
            bytes[name_start..extra_start].to_vec(),
            flags,
            read_at(bytes, position + 10, 2) as u16,
            read_at(bytes, position + 12, 2) as u16,
            read_at(bytes, position + 14, 2) as u16,
            read_at(bytes, position + 16, 4) as u32,
            read_at(bytes, position + 20, 4) as u32,
            read_at(bytes, position + 24, 4) as u32,
            read_at(bytes, position + 38, 4) as u32,
            read_at(bytes, position + 36, 2) as u16,
            bytes[extra_start..comment_start].to_vec(),
            bytes[comment_start..comment_start + comment_len].to_vec(),
            local,
        ));
        position = comment_start + comment_len;
    }
    let mut offsets = layouts.iter().map(|item| item.12).collect::<Vec<_>>();
    offsets.sort_unstable();
    let mut records = HashMap::new();
    for (i, offset) in offsets.iter().enumerate() {
        let end = offsets.get(i + 1).copied().unwrap_or(start);
        records.insert(*offset, bytes[*offset..end].to_vec());
    }
    layouts
        .into_iter()
        .map(|layout| {
            assert_eq!(&bytes[layout.12..layout.12 + 4], b"PK\x03\x04");
            let local_name = read_at(bytes, layout.12 + 26, 2);
            let local_extra = read_at(bytes, layout.12 + 28, 2);
            let data_start = layout.12 + 30 + local_name + local_extra;
            let data_end = data_start + layout.6 as usize;
            ZipItem {
                name: layout.0,
                flags: layout.1,
                method: layout.2,
                time: layout.3,
                date: layout.4,
                crc: layout.5,
                packed: layout.6,
                size: layout.7,
                external: layout.8,
                internal: layout.9,
                extra: layout.10,
                comment: layout.11,
                data: bytes[data_start..data_end].to_vec(),
                record: records.get(&layout.12).unwrap().clone(),
            }
        })
        .collect()
}

fn assert_zip_metadata(old: &ZipItem, new: &ZipItem) {
    assert_eq!(new.method, old.method);
    assert_eq!(new.time, old.time);
    assert_eq!(new.date, old.date);
    assert_eq!(new.crc, old.crc);
    assert_eq!(new.packed, old.packed);
    assert_eq!(new.size, old.size);
    assert_eq!(new.external, old.external);
    assert_eq!(new.internal, old.internal);
    assert_eq!(new.comment, old.comment);
    assert_eq!(new.data, old.data);
}

fn legacy_gbk_zip(source: &Path, original: &str, encoded: &[u8]) -> Vec<u8> {
    assert_eq!(original.len(), encoded.len());
    let mut bytes = fs::read(source).unwrap();
    let mut hits = 0;
    for i in 0..=bytes.len() - original.len() {
        if &bytes[i..i + original.len()] != original.as_bytes() {
            continue;
        }
        let flag_high = if i >= 30 && &bytes[i - 30..i - 26] == b"PK\x03\x04" {
            i - 23
        } else if i >= 46 && &bytes[i - 46..i - 42] == b"PK\x01\x02" {
            i - 37
        } else {
            continue;
        };
        bytes[i..i + encoded.len()].copy_from_slice(encoded);
        bytes[flag_high] &= !0x08;
        hits += 1;
    }
    assert_eq!(hits, 2);
    bytes
}

fn build_tree(
    root: &Path,
    format: Format,
) -> (std::path::PathBuf, Vec<(&'static str, &'static [u8])>) {
    let payload = root.join("payload");
    fs::create_dir_all(payload.join("docs/deep")).unwrap();
    fs::create_dir_all(payload.join("empty")).unwrap();
    fs::create_dir_all(payload.join("other")).unwrap();
    let files = [
        ("docs/same.txt", &b"same"[..]),
        ("docs/deep/data.bin", &b"binary payload\0\xff"[..]),
        ("keep.txt", &b"keep me"[..]),
        ("drop.txt", &b"drop me"[..]),
        ("other/old.txt", &b"old"[..]),
    ];
    for (name, data) in files {
        fs::write(payload.join(name), data).unwrap();
    }
    let archive = root.join(format!("book.{}", format.extension()));
    create(
        &archive,
        &[payload],
        &CreateOptions {
            format,
            ..Default::default()
        },
        &Control::default(),
    )
    .unwrap();
    (archive, files.to_vec())
}

#[test]
fn zip_rename_move_and_recursive_remove_preserve_members_and_metadata() {
    let root = sandbox();
    let (path, files) = build_tree(root.path(), Format::Zip);
    let c = Control::default();
    let before_bytes = fs::read(&path).unwrap();
    let before_zip = zip_items(&before_bytes);
    let before = list(&path, None, &c).unwrap();
    let metadata = before
        .entries
        .iter()
        .map(|entry| (entry.path.clone(), entry_metadata(entry)))
        .collect::<HashMap<_, _>>();

    let rename = ArchiveChange::rename(&before, "payload/keep.txt", "moved/keep.txt", &c).unwrap();
    assert_eq!(rename.paths(), ["moved/keep.txt"]);
    let mut expected_digest = [0u8; 32];
    expected_digest.copy_from_slice(&sha2::Sha256::digest(&before_bytes));
    assert_eq!(rename.source_digest(), expected_digest);
    let cancelled = Control::default();
    cancelled.cancel();
    assert_eq!(
        rename.commit(&before, &cancelled).unwrap_err().code,
        Code::Cancelled
    );
    assert_eq!(fs::read(&path).unwrap(), before_bytes);
    let report = rename.commit(&before, &c).unwrap();
    assert_eq!(report.completed, ["moved/keep.txt"]);
    assert_eq!(
        report.renamed,
        [("payload/keep.txt".to_owned(), "moved/keep.txt".to_owned())]
    );
    assert_eq!(rename.commit(&before, &c).unwrap_err().code, Code::Changed);

    let after_file = list(&path, None, &c).unwrap();
    let moved = after_file
        .entries
        .iter()
        .find(|e| e.path == "moved/keep.txt")
        .unwrap();
    assert_eq!(entry_metadata(moved), metadata["payload/keep.txt"]);
    let after_file_bytes = fs::read(&path).unwrap();
    let after_zip = zip_items(&after_file_bytes);
    let raw_before = before_zip
        .iter()
        .map(|item| (item.name.clone(), &item.record))
        .collect::<HashMap<_, _>>();
    for item in &after_zip {
        if item.name == b"payload/keep.txt" || item.name == b"moved/keep.txt" {
            continue;
        }
        assert_eq!(
            Some(&item.record),
            raw_before.get(&item.name).map(|value| &**value)
        );
    }
    let old_data = &before_zip
        .iter()
        .find(|item| item.name == b"payload/keep.txt")
        .unwrap()
        .data;
    let new_item = after_zip
        .iter()
        .find(|item| item.name == b"moved/keep.txt")
        .unwrap();
    assert_zip_metadata(
        before_zip
            .iter()
            .find(|item| item.name == b"payload/keep.txt")
            .unwrap(),
        new_item,
    );
    assert_eq!(&new_item.data, old_data);
    assert_eq!(
        new_item.comment,
        before_zip
            .iter()
            .find(|item| item.name == b"payload/keep.txt")
            .unwrap()
            .comment
    );
    assert_eq!(
        new_item.extra,
        before_zip
            .iter()
            .find(|item| item.name == b"payload/keep.txt")
            .unwrap()
            .extra
    );

    let directory = ArchiveChange::rename(&after_file, "payload/docs", "moved/docs", &c).unwrap();
    assert_eq!(directory.paths().len(), 4);
    assert!(directory.paths().contains(&"moved/docs".to_owned()));
    assert!(
        directory
            .paths()
            .contains(&"moved/docs/same.txt".to_owned())
    );
    assert!(directory.paths().contains(&"moved/docs/deep".to_owned()));
    assert!(
        directory
            .paths()
            .contains(&"moved/docs/deep/data.bin".to_owned())
    );
    let report = directory.commit(&after_file, &c).unwrap();
    assert_eq!(report.completed.len(), 4);

    let moved_dir = list(&path, None, &c).unwrap();
    for entry in metadata.keys() {
        if let Some(suffix) = entry.strip_prefix("payload/docs")
            && entry != "payload/docs"
        {
            let expected = format!("moved/docs{suffix}");
            let found = moved_dir
                .entries
                .iter()
                .find(|item| item.path == expected)
                .unwrap();
            assert_eq!(entry_metadata(found), metadata[entry]);
        }
    }
    let remove = ArchiveChange::remove(
        &moved_dir,
        &Selection {
            base: String::new(),
            entries: vec!["moved/docs/deep".into()],
        },
        &c,
    )
    .unwrap();
    assert_eq!(remove.paths().len(), 2);
    assert!(remove.paths().contains(&"moved/docs/deep".to_owned()));
    assert!(
        remove
            .paths()
            .contains(&"moved/docs/deep/data.bin".to_owned())
    );
    let report = remove.commit(&moved_dir, &c).unwrap();
    assert_eq!(report.completed, remove.paths());

    let final_archive = list(&path, None, &c).unwrap();
    assert!(!entry_paths(&final_archive).contains("moved/docs/deep"));
    assert!(entry_paths(&final_archive).contains("moved/docs/same.txt"));
    let output = root.path().join("out");
    extract(
        &final_archive,
        &ExtractRequest {
            selection: Selection::all(),
            dest: output.clone(),
            conflict: Conflict::Fail,
        },
        None,
        &c,
    )
    .unwrap();
    for (name, data) in files {
        let final_name = match name {
            "docs/same.txt" => "moved/docs/same.txt",
            "docs/deep/data.bin" => continue,
            "keep.txt" => "moved/keep.txt",
            "drop.txt" => "payload/drop.txt",
            "other/old.txt" => "payload/other/old.txt",
            other => panic!("unexpected fixture entry {other}"),
        };
        assert_eq!(fs::read(output.join(final_name)).unwrap(), data);
    }
}

#[test]
fn seven_non_solid_rename_move_and_recursive_remove_preserve_metadata() {
    let root = sandbox();
    let (path, _) = build_tree(root.path(), Format::Seven);
    let c = Control::default();
    let before = list(&path, None, &c).unwrap();
    assert!(before.update_block().is_none());
    let metadata = before
        .entries
        .iter()
        .map(|entry| (entry.path.clone(), entry_metadata(entry)))
        .collect::<HashMap<_, _>>();

    let rename = ArchiveChange::rename(&before, "payload/keep.txt", "moved/keep.txt", &c).unwrap();
    rename.commit(&before, &c).unwrap();
    let moved = list(&path, None, &c).unwrap();
    assert_eq!(
        entry_metadata(
            moved
                .entries
                .iter()
                .find(|e| e.path == "moved/keep.txt")
                .unwrap()
        ),
        metadata["payload/keep.txt"]
    );

    let directory = ArchiveChange::rename(&moved, "payload/docs", "moved/docs", &c).unwrap();
    directory.commit(&moved, &c).unwrap();
    let moved_dir = list(&path, None, &c).unwrap();
    for (entry, metadata) in &metadata {
        if entry.starts_with("payload/docs") && entry != "payload/docs" {
            let expected = entry.replace("payload/docs", "moved/docs");
            let found = moved_dir
                .entries
                .iter()
                .find(|item| item.path == expected)
                .unwrap();
            assert_eq!(&entry_metadata(found), metadata);
        }
    }
    let remove = ArchiveChange::remove(
        &moved_dir,
        &Selection {
            base: "moved".into(),
            entries: vec!["docs/deep".into()],
        },
        &c,
    )
    .unwrap();
    remove.commit(&moved_dir, &c).unwrap();
    let final_archive = list(&path, None, &c).unwrap();
    assert!(!entry_paths(&final_archive).contains("moved/docs/deep"));
    assert!(entry_paths(&final_archive).contains("moved/docs/same.txt"));
    test(&final_archive, None, &c).unwrap();
}

#[test]
fn rename_and_remove_reject_conflicts_descendants_noops_empty_selection_and_empty_result() {
    for format in [Format::Zip, Format::Seven] {
        let root = sandbox();
        let (path, _) = build_tree(root.path(), format);
        let c = Control::default();
        let archive = list(&path, None, &c).unwrap();
        let before = fs::read(&path).unwrap();

        let cases = [
            ("payload/keep.txt", "payload/drop.txt", Code::Conflict),
            ("payload/docs", "payload/docs/inside", Code::InvalidOption),
            ("payload/keep.txt", "payload/keep.txt", Code::InvalidOption),
            ("payload/missing", "payload/new", Code::MissingEntry),
            ("payload/keep.txt", "../escape", Code::UnsafePath),
            ("payload/drop.txt", "payload/keep.txt/child", Code::Conflict),
            ("payload/docs", "payload/other", Code::Conflict),
        ];
        for (from, to, code) in cases {
            let error = ArchiveChange::rename(&archive, from, to, &c).unwrap_err();
            assert_eq!(
                error.code, code,
                "{format:?} {from} -> {to}: {}",
                error.message
            );
            assert_eq!(fs::read(&path).unwrap(), before);
        }

        assert_eq!(
            ArchiveChange::remove(&archive, &Selection::all(), &c)
                .unwrap_err()
                .code,
            Code::InvalidOption
        );
        assert_eq!(
            ArchiveChange::remove(
                &archive,
                &Selection {
                    base: String::new(),
                    entries: vec!["missing".into()]
                },
                &c
            )
            .unwrap_err()
            .code,
            Code::MissingEntry
        );
        let all_paths = archive
            .entries
            .iter()
            .filter(|entry| entry.path == "payload")
            .map(|entry| entry.path.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            ArchiveChange::remove(
                &archive,
                &Selection {
                    base: String::new(),
                    entries: all_paths
                },
                &c
            )
            .unwrap_err()
            .code,
            Code::InvalidOption
        );
        assert_eq!(fs::read(&path).unwrap(), before);

        let case_plan =
            ArchiveChange::rename(&archive, "payload/keep.txt", "payload/KEEP.txt", &c).unwrap();
        let report = case_plan.commit(&archive, &c).unwrap();
        assert_eq!(report.renamed.len(), 1);
        let reopened = list(&path, None, &c).unwrap();
        assert!(entry_paths(&reopened).contains("payload/KEEP.txt"));
    }
}

#[test]
fn empty_archive_and_implicit_directory_rename_are_safe() {
    let root = sandbox();
    let empty = root.path().join("empty.zip");
    fs::write(&empty, stored_zip(&[])).unwrap();
    let c = Control::default();
    let archive = list(&empty, None, &c).unwrap();
    assert!(archive.entries.is_empty());
    assert_eq!(
        ArchiveChange::rename(&archive, "missing", "new", &c)
            .unwrap_err()
            .code,
        Code::MissingEntry
    );
    assert_eq!(
        ArchiveChange::remove(
            &archive,
            &Selection {
                base: String::new(),
                entries: vec!["missing".into()],
            },
            &c,
        )
        .unwrap_err()
        .code,
        Code::MissingEntry
    );
    assert_eq!(
        ArchiveChange::remove(&archive, &Selection::all(), &c)
            .unwrap_err()
            .code,
        Code::InvalidOption
    );

    let implicit = root.path().join("implicit.zip");
    fs::write(
        &implicit,
        stored_zip(&[("folder/a.txt", b"a"), ("folder/sub/b.txt", b"b")]),
    )
    .unwrap();
    let archive = list(&implicit, None, &c).unwrap();
    assert!(archive.entries.iter().all(|entry| !entry.dir()));
    let plan = ArchiveChange::rename(&archive, "folder", "renamed", &c).unwrap();
    assert_eq!(plan.paths(), ["renamed/a.txt", "renamed/sub/b.txt"]);
    plan.commit(&archive, &c).unwrap();
    let reopened = list(&implicit, None, &c).unwrap();
    assert_eq!(
        entry_paths(&reopened),
        HashSet::from(["renamed/a.txt", "renamed/sub/b.txt"])
    );
}

#[test]
fn manual_gbk_names_rename_and_remove_without_touching_other_raw_records() {
    let root = sandbox();
    let path = root.path().join("manual.zip");
    let source = root.path().join("ab12");
    let keep = root.path().join("keep.txt");
    fs::write(&source, b"manual body").unwrap();
    fs::write(&keep, b"keep body").unwrap();
    let c = Control::default();
    create(&path, &[source, keep], &CreateOptions::default(), &c).unwrap();
    let legacy = legacy_gbk_zip(&path, "ab12", b"\xd6\xd0\xce\xc4");
    fs::write(&path, &legacy).unwrap();
    let original_zip = zip_items(&legacy);
    let keep_record = original_zip
        .iter()
        .find(|item| item.name == b"keep.txt")
        .unwrap()
        .record
        .clone();

    let auto = Arc::new(list(&path, None, &c).unwrap());
    let stale = auto.zip_names("gbk", &c).unwrap();
    assert!(stale.entries.iter().any(|entry| entry.path == "中文"));
    let plan = ArchiveChange::rename(&stale, "中文", "文档", &c).unwrap();
    plan.commit(&stale, &c).unwrap();
    let updated = fs::read(&path).unwrap();
    assert_eq!(
        updated
            .windows(4)
            .filter(|bytes| *bytes == b"\xce\xc4\xb5\xb5")
            .count(),
        2
    );
    for item in zip_items(&updated) {
        if item.name == b"keep.txt" {
            assert_eq!(item.record, keep_record);
        }
        if item.name == b"\xce\xc4\xb5\xb5" {
            assert_eq!(item.flags & 0x800, 0);
        }
    }
    let reopened = Arc::new(list(&path, None, &c).unwrap());
    let decoded = reopened.zip_names("gbk", &c).unwrap();
    assert!(decoded.entries.iter().any(|entry| entry.path == "文档"));
    assert_eq!(
        ArchiveChange::remove(
            &stale,
            &Selection {
                base: String::new(),
                entries: vec!["中文".into()],
            },
            &c,
        )
        .unwrap_err()
        .code,
        Code::Changed
    );
    let before_invalid_rename = fs::read(&path).unwrap();
    assert_eq!(
        ArchiveChange::rename(&decoded, "文档", "😀", &c)
            .unwrap_err()
            .code,
        Code::InvalidOption
    );
    assert_eq!(fs::read(&path).unwrap(), before_invalid_rename);
    let plan = ArchiveChange::remove(
        &decoded,
        &Selection {
            base: String::new(),
            entries: vec!["文档".into()],
        },
        &c,
    )
    .unwrap();
    plan.commit(&decoded, &c).unwrap();
    let reopened = Arc::new(list(&path, None, &c).unwrap());
    let decoded = reopened.zip_names("gbk", &c).unwrap();
    assert_eq!(entry_paths(&decoded), HashSet::from(["keep.txt"]));
}

#[test]
fn nested_archive_rename_and_delete_rebuild_outer_layers() {
    let root = sandbox();
    let inner = root.path().join("inner.zip");
    let outer = root.path().join("outer.zip");
    let c = Control::default();
    let a = root.path().join("one.txt");
    let group = root.path().join("group");
    let b = group.join("two.txt");
    fs::create_dir_all(&group).unwrap();
    fs::write(&a, b"one").unwrap();
    fs::write(&b, b"two").unwrap();
    create(&inner, &[a, group], &CreateOptions::default(), &c).unwrap();
    let sibling = root.path().join("sibling.txt");
    fs::write(&sibling, b"sibling").unwrap();
    create(
        &outer,
        &[inner.clone(), sibling],
        &CreateOptions::default(),
        &c,
    )
    .unwrap();
    let before_outer = list(&outer, None, &c).unwrap();
    let outer_metadata = before_outer
        .entries
        .iter()
        .filter(|entry| entry.path != "inner.zip")
        .map(|entry| (entry.path.clone(), entry_metadata(entry)))
        .collect::<HashMap<_, _>>();
    let sibling_raw = zip_items(&fs::read(&outer).unwrap())
        .into_iter()
        .find(|item| item.name == b"sibling.txt")
        .unwrap()
        .record;
    let outer_arc = Arc::new(before_outer);
    let inner_view = outer_arc.enter("inner.zip", None, &c).unwrap();
    let plan = ArchiveChange::rename(&inner_view, "one.txt", "renamed/one.txt", &c).unwrap();
    plan.commit(&inner_view, &c).unwrap();

    let after_outer = list(&outer, None, &c).unwrap();
    for entry in &after_outer.entries {
        if let Some(metadata) = outer_metadata.get(&entry.path) {
            assert_eq!(&entry_metadata(entry), metadata);
        }
    }
    assert_eq!(
        zip_items(&fs::read(&outer).unwrap())
            .into_iter()
            .find(|item| item.name == b"sibling.txt")
            .unwrap()
            .record,
        sibling_raw
    );
    let outer_arc = Arc::new(after_outer);
    let inner_view = outer_arc.enter("inner.zip", None, &c).unwrap();
    assert!(entry_paths(&inner_view).contains("renamed/one.txt"));
    let plan = ArchiveChange::remove(
        &inner_view,
        &Selection {
            base: String::new(),
            entries: vec!["group".into()],
        },
        &c,
    )
    .unwrap();
    plan.commit(&inner_view, &c).unwrap();
    let outer_arc = Arc::new(list(&outer, None, &c).unwrap());
    let inner_view = outer_arc.enter("inner.zip", None, &c).unwrap();
    assert!(!entry_paths(&inner_view).contains("group"));
    assert!(entry_paths(&inner_view).contains("renamed/one.txt"));
    test(&outer_arc, None, &c).unwrap();
}

#[test]
fn zip_rename_preserves_unicode_name_extras_comments_and_descriptors() {
    let root = sandbox();
    let path = root.path().join("decorated.zip");
    let bytes = zip_fixture(
        &[
            ("folder/", b""),
            ("folder/data.bin", b"data\0\xff"),
            ("keep.txt", b"keep"),
        ],
        true,
    );
    fs::write(&path, &bytes).unwrap();
    let c = Control::default();
    let archive = list(&path, None, &c).unwrap();
    test(&archive, None, &c).unwrap();
    let old_items = zip_items(&bytes);
    let plan = ArchiveChange::rename(&archive, "folder", "moved/文档", &c).unwrap();
    plan.commit(&archive, &c).unwrap();
    let renamed_bytes = fs::read(&path).unwrap();
    assert!(renamed_bytes.ends_with(b"archive comment"));
    let new_items = zip_items(&renamed_bytes);
    for (old, new) in old_items.iter().zip(&new_items) {
        assert_zip_metadata(old, new);
        if old.name.starts_with(b"folder") {
            let expected =
                String::from_utf8(old.name.clone())
                    .unwrap()
                    .replacen("folder", "moved/文档", 1);
            assert_eq!(new.name, expected.as_bytes());
            let mut extra = zip_extra(0x7875, &[1, 2, 0xe8, 3, 2, 0xe9, 3]);
            extra.extend_from_slice(&unicode_path_extra(&expected));
            assert_eq!(new.extra, extra);
            let local_extra_start = 30 + read_at(&new.record, 26, 2);
            let local_extra_end = local_extra_start + read_at(&new.record, 28, 2);
            assert_eq!(&new.record[local_extra_start..local_extra_end], extra);
            let old_name_len = read_at(&old.record, 26, 2);
            let old_extra_len = read_at(&old.record, 28, 2);
            let new_name_len = read_at(&new.record, 26, 2);
            let new_extra_len = read_at(&new.record, 28, 2);
            assert_eq!(
                &new.record[30 + new_name_len + new_extra_len..],
                &old.record[30 + old_name_len + old_extra_len..]
            );
            assert_eq!(&new.record[..26], &old.record[..26]);
        } else {
            assert_eq!(new.record, old.record);
        }
    }
    let renamed = list(&path, None, &c).unwrap();
    assert!(
        renamed
            .entries
            .iter()
            .find(|entry| entry.path == "moved/文档")
            .unwrap()
            .dir()
    );
    let remove = ArchiveChange::remove(
        &renamed,
        &Selection {
            base: String::new(),
            entries: vec!["moved/文档".into()],
        },
        &c,
    )
    .unwrap();
    remove.commit(&renamed, &c).unwrap();
    let remaining = fs::read(&path).unwrap();
    let items = zip_items(&remaining);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].record, old_items[2].record);
    assert_zip_metadata(&old_items[2], &items[0]);
    assert!(remaining.ends_with(b"archive comment"));
}

#[test]
fn rename_cannot_normalize_an_untrusted_unicode_path_field() {
    let root = sandbox();
    let path = root.path().join("conflict.zip");
    let control = Control::default();
    let mut bytes = zip_fixture(&[("first.txt", b"important"), ("keep.txt", b"other")], true);
    let block = unicode_path_extra("first.txt");
    let offset = bytes.windows(block.len()).position(|s| s == block).unwrap();
    write_u32(&mut bytes, offset + 5, 0);
    fs::write(&path, &bytes).unwrap();
    let archive = list(&path, None, &control).unwrap();
    let result = ArchiveChange::rename(&archive, "first.txt", "second.txt", &control)
        .and_then(|plan| plan.commit(&archive, &control));
    assert_eq!(result.unwrap_err().code, Code::ReadOnly);
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn same_archive_move_replays_the_verified_source_decoder_before_removal() {
    use taba_core::manage::{Location, Plan};
    let root = sandbox();
    let source = root.path().join("ab12");
    let target = root.path().join("target");
    let path = root.path().join("manual-move.zip");
    fs::write(&source, b"manual body").unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(target.join("keep.txt"), b"keep").unwrap();
    let c = Control::default();
    create(&path, &[source, target], &CreateOptions::default(), &c).unwrap();
    fs::write(&path, legacy_gbk_zip(&path, "ab12", b"\xd6\xd0\xce\xc4")).unwrap();
    let a = Arc::new(list(&path, None, &c).unwrap())
        .zip_names("gbk", &c)
        .unwrap();
    let original = fs::read(&path).unwrap();
    let auto = Arc::new(list(&path, None, &c).unwrap());
    assert_ne!(a.entries, auto.entries);
    for cut in [false, true] {
        let rejected = Plan::transfer(
            Location::Archive(a.clone(), String::new()),
            vec!["中文".into()],
            Location::Archive(auto.clone(), "target".into()),
            cut,
            &c,
        )
        .unwrap_err();
        assert_eq!(rejected.code, Code::Conflict);
        assert_eq!(fs::read(&path).unwrap(), original);
    }
    let plan = Plan::transfer(
        Location::Archive(a.clone(), String::new()),
        vec!["中文".into()],
        Location::Archive(a, "target".into()),
        true,
        &c,
    )
    .unwrap();
    let result = plan.commit(false, &c).unwrap();
    assert_eq!(result.completed, ["中文"]);
    let current = Arc::new(list(&path, None, &c).unwrap())
        .zip_names("gbk", &c)
        .unwrap();
    assert!(!current.entries.iter().any(|e| e.path == "中文"));
    assert!(
        current
            .entries
            .iter()
            .any(|e| e.path == "target/中文" && e.size == Some(11))
    );
    assert!(current.entries.iter().any(|e| e.path == "target/keep.txt"));
}

#[test]
fn altered_display_mapping_cannot_authorize_deleting_a_different_record() {
    for format in [Format::Zip, Format::Seven] {
        let root = sandbox();
        let (path, _) = build_tree(root.path(), format);
        let before = fs::read(&path).unwrap();
        let c = Control::default();
        let mut archive = list(&path, None, &c).unwrap();
        let entry = archive
            .entries
            .iter_mut()
            .find(|e| e.path == "payload/keep.txt")
            .unwrap();
        entry.path = "payload/alias.txt".into();
        let selection = Selection {
            base: "payload".into(),
            entries: vec!["alias.txt".into()],
        };
        let loaded = list(&path, None, &c).unwrap();
        for opened in [&archive, &loaded] {
            let result = ArchiveChange::remove(&archive, &selection, &c)
                .and_then(|change| change.commit(opened, &c));
            assert_eq!(result.unwrap_err().code, Code::Changed);
            assert_eq!(fs::read(&path).unwrap(), before);
        }
    }
}
