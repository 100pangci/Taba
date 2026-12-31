use crate::*;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub(super) struct Desired {
    pub(super) rel: String,
    pub(super) dir: bool,
    pub(super) explicit: bool,
    pub(super) index: Option<u32>,
}

pub(super) struct Prepared {
    pub(super) file: PathBuf,
    pub(super) stamp: Stamp,
    pub(super) digest: [u8; 32],
}

pub(super) fn relative_entry(value: &str) -> Result<String> {
    if value.is_empty() {
        return Err(Error::option("create.source"));
    }
    relative(value)
}

pub(super) fn relative_base(value: &str) -> Result<String> {
    if value.is_empty() {
        Ok(String::new())
    } else {
        relative_entry(value)
    }
}

pub(super) fn new_component(value: &str) -> Result<String> {
    if value.is_empty() || value.contains(['/', '\\']) {
        return Err(Error::option("create.filename"));
    }
    validate_component(value)?;
    Ok(value.to_owned())
}

pub(super) fn normalized_entries(entries: &[String], c: &Control) -> Result<Vec<String>> {
    if entries.is_empty() {
        return Err(Error::option("create.source"));
    }
    let mut result = Vec::<String>::with_capacity(entries.len());
    let mut seen = std::collections::BTreeSet::new();
    for raw in entries {
        c.check()?;
        check_selection_name(raw)?;
        let rel = relative_entry(raw)?;
        let rel_key = key(&rel);
        let prefix = format!("{rel_key}/");
        if rel_key
            .match_indices('/')
            .any(|(end, _)| seen.contains(&rel_key[..end]))
            || seen
                .range(prefix.clone()..)
                .next()
                .is_some_and(|k: &String| k.starts_with(&prefix))
            || !seen.insert(rel_key)
        {
            return Err(Error::msg(Code::Ambiguous, "transfer.overlap").at(&rel));
        }
        result.push(rel);
    }
    Ok(result)
}

fn check_selection_name(raw: &str) -> Result<()> {
    if raw
        .split(['/', '\\'])
        .any(|part| part == "." || part == "..")
    {
        return Err(Error::msg(Code::UnsafePath, "paths.unsafe").at(raw));
    }
    Ok(())
}

pub(super) fn desired_tree(actual: Vec<Desired>) -> Result<Vec<Desired>> {
    let mut nodes = std::collections::BTreeMap::<String, Desired>::new();
    for node in actual {
        let rel = relative_entry(&node.rel)?;
        let mut parent = parent_entry(&rel).to_owned();
        loop {
            if let Some(existing) = nodes.get_mut(&parent) {
                if !existing.dir {
                    return Err(Error::msg(Code::Ambiguous, "extract.ambiguity").at(&parent));
                }
                break;
            }
            nodes.insert(
                parent.clone(),
                Desired {
                    rel: parent.clone(),
                    dir: true,
                    explicit: false,
                    index: None,
                },
            );
            if parent.is_empty() {
                break;
            }
            parent = parent_entry(&parent).to_owned();
        }
        match nodes.get_mut(&rel) {
            Some(existing) => {
                if existing.dir != node.dir {
                    return Err(Error::msg(Code::Ambiguous, "extract.ambiguity").at(&rel));
                }
                if node.explicit {
                    if existing.explicit
                        && (existing.index.is_some() && node.index.is_some()
                            || existing.index != node.index)
                    {
                        return Err(Error::msg(Code::Ambiguous, "extract.ambiguity").at(&rel));
                    }
                    existing.explicit = true;
                    existing.index = node.index;
                }
            }
            None => {
                nodes.insert(rel.clone(), Desired { rel, ..node });
            }
        }
    }
    nodes.remove("");
    let mut result = nodes.into_values().collect::<Vec<_>>();
    result.sort_by(|left, right| {
        left.rel
            .bytes()
            .filter(|byte| *byte == b'/')
            .count()
            .cmp(&right.rel.bytes().filter(|byte| *byte == b'/').count())
            .then_with(|| left.rel.cmp(&right.rel))
    });
    Ok(result)
}

pub(super) fn full_archive_path(base: &str, rel: &str) -> String {
    join_entry(base, rel)
}

pub(super) fn strip_archive_base<'a>(path: &'a str, base: &str) -> Option<&'a str> {
    if base.is_empty() {
        Some(path)
    } else {
        path.strip_prefix(base)
            .and_then(|tail| tail.strip_prefix('/'))
    }
}

pub(super) fn path_within(candidate: &Path, ancestor: &Path) -> bool {
    let candidate = key(&candidate.to_string_lossy());
    let ancestor = key(&ancestor.to_string_lossy());
    let ancestor = ancestor.trim_end_matches('/');
    candidate == ancestor || is_below(&candidate, ancestor)
}

pub(super) fn attach_partial(mut error: Error, report: Report) -> Error {
    if error.partial.is_none()
        && (report.has_output() || !report.skipped.is_empty() || !report.failed.is_empty())
    {
        error.partial = Some(Box::new(report));
    }
    error
}

pub(super) fn copy_file(
    source: &Path,
    expected: &Stamp,
    stage: &Stage,
    destination: &Path,
    c: &Control,
) -> Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};

    let mut input = open_snapshot(source, expected)?;
    let mut output = stage.create(destination)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        c.check()?;
        let count = input.read(&mut buffer).map_err(|e| Error::io(e, source))?;
        if count == 0 {
            break;
        }
        output
            .write_all(&buffer[..count])
            .map_err(|e| Error::io(e, destination))?;
        hash.update(&buffer[..count]);
        c.update(|progress| {
            progress.bytes += count as u64;
            progress.done += count as u64;
        })?;
    }
    output.sync_all().map_err(|e| Error::io(e, destination))?;
    drop(output);
    stage.seal(destination)?;
    let digest: [u8; 32] = hash.finalize().into();
    let staged_file = stage.open_owned(destination, false)?;
    let staged = extract::hash_open(&staged_file, c)?;
    if staged != digest || source_digest(source, expected, c)? != digest {
        return Err(Error::msg(Code::Changed, "create.changed").at(source));
    }
    Ok(digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_overlap_is_order_independent_and_cancellable() {
        for roots in [
            ["Top/Deep/File", "top"],
            ["TOP", "top/deep/File"],
            ["File", "file"],
        ] {
            let error =
                normalized_entries(&roots.map(str::to_owned), &Control::default()).unwrap_err();
            assert_eq!(error.code, Code::Ambiguous);
        }
        let names = ["Top", "Top-1", "Top/../file"].map(str::to_owned);
        assert_eq!(
            normalized_entries(&names, &Control::default())
                .unwrap_err()
                .code,
            Code::UnsafePath
        );
        let c = Control::default();
        let names: Vec<_> = (0..10_000).map(|i| format!("top/f-{i}")).collect();
        assert_eq!(normalized_entries(&names, &c).unwrap(), names);
        c.cancel();
        assert_eq!(
            normalized_entries(&names, &c).unwrap_err().code,
            Code::Cancelled
        );
    }
}
