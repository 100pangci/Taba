//! Look up immediate folders and archive candidates on a cancellable reader.
use super::*;
use std::{cmp::Ordering, collections::BinaryHeap};

pub const ADDRESS_COMPLETION_LIMIT: usize = 32;
pub const TREE_CHILDREN_LIMIT: usize = 256;
const CANDIDATE_SCAN_LIMIT: usize = 65_536;

struct Ranked<T> {
    dir: bool,
    lower: String,
    name: String,
    value: T,
}
impl<T> PartialEq for Ranked<T> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl<T> Eq for Ranked<T> {}
impl<T> PartialOrd for Ranked<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl<T> Ord for Ranked<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        // BinaryHeap's root is the least desirable candidate. Directories sort
        // first in the final result, then natural name order.
        other
            .dir
            .cmp(&self.dir)
            .then_with(|| natord::compare(&self.lower, &other.lower))
            .then_with(|| self.lower.cmp(&other.lower))
            .then_with(|| self.name.cmp(&other.name))
    }
}

fn offer_candidate<T>(
    heap: &mut BinaryHeap<Ranked<T>>,
    seen: &mut HashSet<String>,
    value: T,
    dir: bool,
    name: String,
    limit: usize,
) {
    if limit == 0 || !seen.insert(name.clone()) {
        return;
    }
    let candidate = Ranked {
        dir,
        lower: name.to_lowercase(),
        name,
        value,
    };
    if heap.len() < limit {
        heap.push(candidate);
        return;
    }
    if heap.peek().is_some_and(|worst| candidate < *worst) {
        if let Some(removed) = heap.pop() {
            seen.remove(&removed.name);
        }
        heap.push(candidate);
    } else {
        seen.remove(&candidate.name);
    }
}

fn finish_ranked<T>(heap: BinaryHeap<Ranked<T>>) -> Vec<T> {
    let mut items = heap.into_vec();
    items.sort_by(|left, right| {
        right
            .dir
            .cmp(&left.dir)
            .then_with(|| natord::compare(&left.lower, &right.lower))
            .then_with(|| left.lower.cmp(&right.lower))
            .then_with(|| left.name.cmp(&right.name))
    });
    items.into_iter().map(|item| item.value).collect()
}

fn archive_hint(path: &Path) -> bool {
    Format::for_path(path).is_some() || Format::executable_hint(path)
}

fn archive_chain(archive: &Archive) -> Vec<String> {
    archive
        .chain
        .iter()
        .map(|member| member.path.clone())
        .collect()
}

fn archive_at_chain(
    source: &Path,
    chain: &[String],
    catalog: &Catalog,
    c: &Control,
) -> Result<Arc<Archive>> {
    c.check()?;
    if let Some(current) = &catalog.archive
        && catalog.source == source
    {
        current.check_source_with(c)?;
        let mut candidates = Vec::new();
        let mut archive = current.clone();
        loop {
            let prefix = archive_chain(&archive);
            if chain.starts_with(&prefix) {
                candidates.push((prefix, archive.clone()));
            }
            let Some(parent) = archive.parent.clone() else {
                break;
            };
            archive = parent;
        }
        let (matched, mut target) = candidates
            .into_iter()
            .max_by_key(|(prefix, _)| prefix.len())
            .ok_or_else(|| Error::option("nav.location"))?;
        for part in &chain[matched.len()..] {
            c.check()?;
            target = Arc::new(target.enter(part, None, c)?);
        }
        return Ok(target);
    }
    if chain.is_empty() {
        Ok(Arc::new(crate::list(source, None, c)?))
    } else {
        Ok(Arc::new(crate::list_chain(source, chain, None, c)?))
    }
}

fn entry_archive_candidate(entry: &Entry) -> bool {
    !entry.link && !entry.dir() && archive_hint(Path::new(&entry.path))
}

fn scan_archive_children(
    archive: &Archive,
    base: &str,
    c: &Control,
    mut visit: impl FnMut(&str, bool, bool) -> Result<()>,
) -> Result<()> {
    let mut seen = HashSet::new();
    for (index, entry) in archive.entries.iter().enumerate() {
        if index >= CANDIDATE_SCAN_LIMIT {
            break;
        }
        if index % 128 == 0 {
            c.check()?;
        }
        if entry.link {
            continue;
        }
        let suffix = if base.is_empty() {
            entry.path.as_str()
        } else if entry.path == base {
            continue;
        } else {
            let Some(suffix) = entry
                .path
                .strip_prefix(base)
                .and_then(|suffix| suffix.strip_prefix('/'))
            else {
                continue;
            };
            suffix
        };
        if suffix.is_empty() {
            continue;
        }
        let (name, nested) = suffix
            .split_once('/')
            .map_or((suffix, false), |(name, _)| (name, true));
        if name.is_empty() {
            continue;
        }
        let dir = nested || entry.dir();
        let archive = !dir && entry_archive_candidate(entry);
        if (!dir && !archive) || !seen.insert(name.to_owned()) {
            continue;
        }
        visit(name, dir, archive)?;
    }
    c.check()
}

fn last_disk_separator(text: &str) -> Option<usize> {
    #[cfg(windows)]
    {
        text.rfind(['/', '\\'])
    }
    #[cfg(not(windows))]
    {
        text.rfind('/')
    }
}

/// Complete a physical destination without offering archives as folders.
pub fn complete_directories(text: &str, base: &Path, c: &Control) -> Result<Vec<String>> {
    complete_disk(text, base, true, c)
}
fn complete_disk(text: &str, disk: &Path, folders_only: bool, c: &Control) -> Result<Vec<String>> {
    c.check()?;
    let separator = last_disk_separator(text);
    let (parent_text, leaf) =
        separator.map_or(("", text), |index| (&text[..=index], &text[index + 1..]));
    let needle = leaf.to_lowercase();
    let typed = if parent_text.is_empty() {
        disk.to_path_buf()
    } else {
        let parent = Path::new(parent_text);
        if parent.is_absolute() {
            parent.to_path_buf()
        } else {
            disk.join(parent)
        }
    };
    let base = normal(&typed)?;
    let metadata = match fs::metadata(&base) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(Error::io(error, &base)),
    };
    if !metadata.is_dir() {
        return Ok(Vec::new());
    }
    let mut heap = BinaryHeap::new();
    let mut seen = HashSet::new();
    for (index, entry) in fs::read_dir(&base)
        .map_err(|error| Error::io(error, &base))?
        .enumerate()
    {
        if index >= CANDIDATE_SCAN_LIMIT {
            break;
        }
        if index % 128 == 0 {
            c.check()?;
        }
        let entry = entry.map_err(|error| Error::io(error, &base))?;
        let Some(name) = entry.file_name().into_string().ok() else {
            continue;
        };
        if !name.to_lowercase().starts_with(&needle) {
            continue;
        }
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|error| Error::io(error, &path))?;
        if reparse(&metadata) {
            continue;
        }
        let dir = metadata.is_dir();
        if !dir && (folders_only || !metadata.is_file() || !archive_hint(&path)) {
            continue;
        }
        let output = format!("{parent_text}{name}");
        offer_candidate(
            &mut heap,
            &mut seen,
            output,
            dir,
            name,
            ADDRESS_COMPLETION_LIMIT,
        );
    }
    c.check()?;
    Ok(finish_ranked(heap))
}

fn split_entry_base(base: &str) -> (&str, &str) {
    base.rsplit_once('/').unwrap_or(("", base))
}

fn complete_archive(text: &str, catalog: &Catalog, c: &Control) -> Result<Vec<String>> {
    let place = Place::parse(text, catalog.disk_dir())?;
    validate_place(&place)?;
    c.check()?;
    let (parent_base, leaf) = split_entry_base(&place.base);
    let needle = leaf.to_lowercase();
    let mut heap = BinaryHeap::new();
    let mut seen = HashSet::new();
    let fast_archive = if catalog.source == place.source {
        catalog
            .archive
            .as_deref()
            .filter(|archive| archive_chain(archive) == place.chain)
    } else {
        None
    };
    if let Some(archive) = fast_archive {
        archive.check_source_with(c)?;
        let Some(indices) = catalog.children.get(parent_base) else {
            return Ok(Vec::new());
        };
        for (index, &row_index) in indices.iter().enumerate() {
            if index >= CANDIDATE_SCAN_LIMIT {
                break;
            }
            if index % 128 == 0 {
                c.check()?;
            }
            let row = &catalog.rows[row_index];
            if row.link || !row.lower().starts_with(&needle) {
                continue;
            }
            let candidate = if row.dir {
                Place {
                    source: place.source.clone(),
                    chain: place.chain.clone(),
                    base: row.id.clone(),
                }
            } else if row.archive_candidate() {
                let mut chain = place.chain.clone();
                chain.push(row.id.clone());
                if chain.len() >= MAX_LAYERS {
                    continue;
                }
                Place {
                    source: place.source.clone(),
                    chain,
                    base: String::new(),
                }
            } else {
                continue;
            };
            offer_candidate(
                &mut heap,
                &mut seen,
                candidate.address(true),
                row.dir,
                row.name().to_owned(),
                ADDRESS_COMPLETION_LIMIT,
            );
        }
    } else {
        let archive = match archive_at_chain(&place.source, &place.chain, catalog, c) {
            Ok(archive) => archive,
            Err(error)
                if matches!(
                    error.code,
                    Code::NotFound
                        | Code::MissingEntry
                        | Code::Unsupported
                        | Code::PasswordRequired
                ) =>
            {
                return Ok(Vec::new());
            }
            Err(error) => return Err(error),
        };
        scan_archive_children(&archive, parent_base, c, |name, dir, is_archive| {
            if !name.to_lowercase().starts_with(&needle) {
                return Ok(());
            }
            let candidate = if dir {
                Place {
                    source: place.source.clone(),
                    chain: place.chain.clone(),
                    base: join_entry(parent_base, name),
                }
            } else if is_archive {
                let mut chain = place.chain.clone();
                chain.push(join_entry(parent_base, name));
                if chain.len() >= MAX_LAYERS {
                    return Ok(());
                }
                Place {
                    source: place.source.clone(),
                    chain,
                    base: String::new(),
                }
            } else {
                return Ok(());
            };
            offer_candidate(
                &mut heap,
                &mut seen,
                candidate.address(true),
                dir,
                name.to_owned(),
                ADDRESS_COMPLETION_LIMIT,
            );
            Ok(())
        })?;
    }
    c.check()?;
    Ok(finish_ranked(heap))
}

pub fn complete_address(text: &str, catalog: &Catalog, c: &Control) -> Result<Vec<String>> {
    c.check()?;
    if text.is_empty() {
        return Ok(Vec::new());
    }
    if text.contains(" » \\") || text.contains(" » /") {
        complete_archive(text, catalog, c)
    } else {
        complete_disk(text, catalog.disk_dir(), false, c)
    }
}

fn tree_disk(place: &Place, c: &Control) -> Result<Vec<Place>> {
    if !place.base.is_empty() || !place.chain.is_empty() {
        return Err(Error::option("nav.location"));
    }
    let source = normal(&place.source)?;
    let mut heap = BinaryHeap::new();
    let mut seen = HashSet::new();
    for (index, entry) in fs::read_dir(&source)
        .map_err(|error| Error::io(error, &source))?
        .enumerate()
    {
        if index >= CANDIDATE_SCAN_LIMIT {
            break;
        }
        if index % 128 == 0 {
            c.check()?;
        }
        let entry = entry.map_err(|error| Error::io(error, &source))?;
        let Some(name) = entry.file_name().into_string().ok() else {
            continue;
        };
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|error| Error::io(error, &path))?;
        if reparse(&metadata) {
            continue;
        }
        let dir = metadata.is_dir();
        if !dir && !(metadata.is_file() && archive_hint(&path)) {
            continue;
        }
        offer_candidate(
            &mut heap,
            &mut seen,
            Place::disk(path),
            dir,
            name,
            TREE_CHILDREN_LIMIT,
        );
    }
    c.check()?;
    Ok(finish_ranked(heap))
}

pub fn tree_children(place: &Place, catalog: &Catalog, c: &Control) -> Result<Vec<Place>> {
    validate_place(place)?;
    c.check()?;
    let archive_context = !place.chain.is_empty()
        || (catalog.archive.is_some() && catalog.source == place.source)
        || match fs::metadata(&place.source) {
            Ok(metadata) => metadata.is_file() && archive_hint(&place.source),
            Err(error) => return Err(Error::io(error, &place.source)),
        };
    if !archive_context {
        return tree_disk(place, c);
    }
    let fast_archive = if catalog.source == place.source {
        catalog
            .archive
            .as_deref()
            .filter(|archive| archive_chain(archive) == place.chain)
    } else {
        None
    };
    let mut heap = BinaryHeap::new();
    let mut seen = HashSet::new();
    if let Some(archive) = fast_archive {
        archive.check_source_with(c)?;
        let indices = catalog
            .children
            .get(&place.base)
            .ok_or_else(|| Error::msg(Code::MissingEntry, "nav.absent").at(&place.base))?;
        for (index, &row_index) in indices.iter().enumerate() {
            if index >= CANDIDATE_SCAN_LIMIT {
                break;
            }
            if index % 128 == 0 {
                c.check()?;
            }
            let row = &catalog.rows[row_index];
            if row.link {
                continue;
            }
            let child = if row.dir {
                Place {
                    source: place.source.clone(),
                    chain: place.chain.clone(),
                    base: row.id.clone(),
                }
            } else if row.archive_candidate() {
                let mut chain = place.chain.clone();
                chain.push(row.id.clone());
                if chain.len() >= MAX_LAYERS {
                    continue;
                }
                Place {
                    source: place.source.clone(),
                    chain,
                    base: String::new(),
                }
            } else {
                continue;
            };
            offer_candidate(
                &mut heap,
                &mut seen,
                child,
                row.dir,
                row.name().to_owned(),
                TREE_CHILDREN_LIMIT,
            );
        }
    } else {
        let archive = archive_at_chain(&place.source, &place.chain, catalog, c)?;
        scan_archive_children(&archive, &place.base, c, |name, dir, is_archive| {
            let child = if dir {
                Place {
                    source: place.source.clone(),
                    chain: place.chain.clone(),
                    base: join_entry(&place.base, name),
                }
            } else if is_archive {
                let mut chain = place.chain.clone();
                chain.push(join_entry(&place.base, name));
                if chain.len() >= MAX_LAYERS {
                    return Ok(());
                }
                Place {
                    source: place.source.clone(),
                    chain,
                    base: String::new(),
                }
            } else {
                return Ok(());
            };
            offer_candidate(
                &mut heap,
                &mut seen,
                child,
                dir,
                name.to_owned(),
                TREE_CHILDREN_LIMIT,
            );
            Ok(())
        })?;
    }
    c.check()?;
    Ok(finish_ranked(heap))
}
