use super::*;
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct SmartPlan {
    request: ExtractRequest,
    policy: Option<MemberPolicy>,
    target_parent: PathBuf,
    target: PathBuf,
    mappings: Arc<Vec<Mapping>>,
    skipped: Arc<Vec<String>>,
    reserved: Vec<PathBuf>,
    collisions: Vec<PathBuf>,
    archive_binding: [u8; 32],
    temp_required: Option<u64>,
    temp_available: u64,
}

impl SmartPlan {
    pub(crate) fn fingerprint(&self) -> [u8; 32] {
        self.archive_binding
    }

    pub(crate) fn into_mappings(self) -> Vec<Mapping> {
        Arc::unwrap_or_clone(self.mappings)
    }

    /// Build a preview bound to this archive snapshot and extraction request.
    /// The request destination is the parent directory selected by the caller.
    pub fn new(
        archive: &Archive,
        request: &ExtractRequest,
        policy: Option<MemberPolicy>,
        reserved: &[PathBuf],
        control: &Control,
    ) -> Result<Self> {
        control.check()?;
        archive.check_source_with(control)?;
        let (mut mappings, skipped) = map_request(archive, request, policy, control)?;
        let parent = normal(&request.dest)?;
        let single_root = single_directory_root(archive, &mappings, control)?;
        let target = if let Some(root) = single_root.as_deref() {
            let prefix = format!("{root}/");
            let mut relative = Vec::with_capacity(mappings.len());
            for mapping in mappings.drain(..) {
                control.check()?;
                if mapping.output == root {
                    continue;
                }
                let Some(output) = mapping.output.strip_prefix(&prefix) else {
                    return Err(
                        Error::msg(Code::Changed, "extract.smart_stale").at(&mapping.output)
                    );
                };
                relative.push(Mapping {
                    index: mapping.index,
                    output: output.to_owned(),
                });
            }
            mappings = relative;
            normal(&parent.join(root))?
        } else {
            let name = archive
                .suggested
                .file_name()
                .and_then(|value| value.to_str())
                .filter(|value| !value.is_empty())
                .or_else(|| {
                    archive
                        .path
                        .file_stem()
                        .and_then(|value| value.to_str())
                        .filter(|value| !value.is_empty())
                })
                .ok_or_else(|| Error::option("extract.smart_name"))?;
            relative(name)?;
            normal(&parent.join(name))?
        };
        mappings.retain(|mapping| !mapping.output.is_empty());
        check_mapped(archive, &mappings, control)?;
        let temp_required = required_space(archive, &mappings, control)?;
        let temp_available = available_space(&target)?;
        let reserved = reserved
            .iter()
            .map(|path| normal(path))
            .collect::<Result<Vec<_>>>()?;
        let collisions = collisions(&target, &reserved, control)?;
        Ok(Self {
            request: request.clone(),
            policy,
            target_parent: parent,
            target,
            mappings: Arc::new(mappings),
            skipped: Arc::new(skipped),
            reserved,
            collisions,
            archive_binding: archive_binding(archive, control)?,
            temp_required,
            temp_available,
        })
    }

    /// Return the full output directory shown by the preview.
    pub fn target(&self) -> &Path {
        &self.target
    }

    /// Return the paths relative to `target` that the preview will extract.
    pub fn mappings(&self) -> &[Mapping] {
        &self.mappings
    }

    /// Return the known temporary byte requirement, or `None` for unknown-size
    /// installer members whose size is measured during extraction.
    pub fn temp_required(&self) -> Option<u64> {
        self.temp_required
    }

    /// Return currently available space near the planned output directory.
    pub fn temp_available(&self) -> u64 {
        self.temp_available
    }

    /// Return output paths that currently overlap another plan or disk entry.
    pub fn collisions(&self) -> &[PathBuf] {
        &self.collisions
    }

    /// Return members omitted by an explicit member policy.
    pub fn skipped(&self) -> &[String] {
        &self.skipped
    }

    /// Suggest an unused sibling on initial interactive preview only. Never
    /// change the target during execution or when checking an explicit name.
    pub fn suggest_sibling(&mut self, control: &Control) -> Result<bool> {
        if self.collisions.is_empty() {
            return Ok(false);
        }
        let parent = &self.target_parent;
        let mut names = HashSet::new();
        if existing(parent)?.is_some() {
            for entry in fs::read_dir(parent).map_err(|e| Error::io(e, parent))? {
                control.check()?;
                names.insert(key(&entry
                    .map_err(|e| Error::io(e, parent))?
                    .file_name()
                    .to_string_lossy()));
            }
        }
        let base = self
            .target
            .file_name()
            .ok_or_else(|| Error::option("extract.smart_name"))?
            .to_string_lossy();
        for n in 2..=100_000 {
            control.check()?;
            let name = format!("{base} ({n})");
            if names.contains(&key(&name)) {
                continue;
            }
            let candidate = parent.join(name);
            if self.reserved.iter().any(|p| overlaps(p, &candidate)) {
                continue;
            }
            self.set_target(candidate, control)?;
            return Ok(self.collisions.is_empty());
        }
        Err(Error::msg(Code::Limit, "plan.limit"))
    }

    /// Explicitly change the output directory and refresh its collision and
    /// temporary-space preview. The new directory must remain under the
    /// original request parent.
    pub fn set_target(&mut self, target: impl AsRef<Path>, control: &Control) -> Result<()> {
        control.check()?;
        let target = normal(target.as_ref())?;
        if target.parent() != Some(self.target_parent.as_path()) {
            return Err(Error::option("extract.smart_parent").at(target));
        }
        let temp_available = available_space(&target)?;
        let collisions = collisions(&target, &self.reserved, control)?;
        self.target = target;
        self.collisions = collisions;
        self.temp_available = temp_available;
        Ok(())
    }

    pub(crate) fn verify_binding(
        &self,
        archive: &Archive,
        request: &ExtractRequest,
        policy: Option<MemberPolicy>,
        control: &Control,
    ) -> Result<()> {
        if request.selection != self.request.selection
            || request.dest != self.request.dest
            || request.conflict != self.request.conflict
            || policy != self.policy
        {
            return Err(Error::msg(Code::Changed, "extract.smart_stale").at(&self.target));
        }
        archive.check_source_with(control)?;
        if archive_binding(archive, control)? != self.archive_binding {
            return Err(Error::msg(Code::Changed, "extract.smart_stale").at(&archive.path));
        }
        Ok(())
    }

    /// Execute the exact preview after rechecking the request, archive, and
    /// output directory. A newly occupied target returns a conflict.
    pub fn execute(
        &self,
        archive: &Archive,
        request: &ExtractRequest,
        policy: Option<MemberPolicy>,
        password: Option<&str>,
        control: &Control,
    ) -> Result<Report> {
        control.begin("stage.mapping", None)?;
        self.verify_binding(archive, request, policy, control)?;
        let latest_collisions = collisions(&self.target, &self.reserved, control)?;
        if let Some(path) = latest_collisions.first() {
            return Err(Error::conflict(path));
        }
        control.check()?;
        let mut adjusted = request.clone();
        adjusted.dest.clone_from(&self.target);
        let report = Report {
            warnings: archive.warnings,
            skipped: self.skipped.as_ref().clone(),
            ..Default::default()
        };
        extract_mapped(
            archive,
            &adjusted,
            Extraction {
                mapped: &self.mappings,
                policy,
                report,
                require_new_root: true,
            },
            password,
            control,
        )
    }
}

fn map_request(
    archive: &Archive,
    request: &ExtractRequest,
    policy: Option<MemberPolicy>,
    control: &Control,
) -> Result<(Vec<Mapping>, Vec<String>)> {
    if let Some(policy) = policy {
        if request.selection != Selection::all() {
            return Err(Error::option("extract.policy_scope"));
        }
        let plan = policy.plan(archive, control)?;
        let skipped = plan
            .skipped
            .into_iter()
            .map(|entry| format!("#{} {}", entry.index, entry.path))
            .collect();
        Ok((plan.mapped, skipped))
    } else {
        Ok((
            map_with_control(archive, &request.selection, Some(control))?,
            Vec::new(),
        ))
    }
}

fn single_directory_root(
    archive: &Archive,
    mapped: &[Mapping],
    control: &Control,
) -> Result<Option<String>> {
    let mut root = None;
    for mapping in mapped {
        control.check()?;
        let entry = archive
            .entries
            .get(mapping.index as usize)
            .ok_or_else(|| Error::msg(Code::Changed, "extract.smart_stale"))?;
        let (name, nested) = mapping
            .output
            .split_once('/')
            .map_or((mapping.output.as_str(), false), |(first, _)| (first, true));
        if !nested && !entry.dir() {
            return Ok(None);
        }
        match root {
            Some(previous) if previous != name => return Ok(None),
            None => root = Some(name),
            _ => (),
        }
    }
    Ok(root.map(str::to_owned))
}

fn check_mapped(archive: &Archive, mapped: &[Mapping], control: &Control) -> Result<()> {
    for mapping in mapped {
        control.check()?;
        let entry = archive
            .entries
            .get(mapping.index as usize)
            .ok_or_else(|| Error::msg(Code::Changed, "extract.smart_stale"))?;
        if !mapping.output.is_empty() {
            relative(&mapping.output)?;
        } else if !entry.dir() {
            return Err(Error::msg(Code::UnsafePath, "extract.link").at(&entry.path));
        }
    }
    check_paths(
        mapped
            .iter()
            .filter(|mapping| !mapping.output.is_empty())
            .map(|mapping| {
                (
                    &archive.entries[mapping.index as usize],
                    mapping.output.as_str(),
                )
            }),
        Some(control),
    )
}

fn required_space(archive: &Archive, mapped: &[Mapping], control: &Control) -> Result<Option<u64>> {
    let mut total = 0_u64;
    let mut unknown = false;
    for mapping in mapped {
        control.check()?;
        let entry = &archive.entries[mapping.index as usize];
        if entry.dir() {
            continue;
        }
        match entry.size {
            Some(size) => {
                total = total
                    .checked_add(size)
                    .filter(|value| *value <= 1_u64 << 40)
                    .ok_or_else(|| Error::msg(Code::Limit, "extract.limit").at(&archive.path))?;
            }
            None if archive.format == Format::Nsis => unknown = true,
            None => return Err(Error::msg(Code::Limit, "extract.unknown").at(&entry.path)),
        }
    }
    Ok((!unknown).then_some(total))
}

fn collisions(target: &Path, reserved: &[PathBuf], control: &Control) -> Result<Vec<PathBuf>> {
    nearest(target)?;
    let mut result = Vec::new();
    if existing(target)?.is_some() {
        result.push(target.to_owned());
    }
    if let (Some(parent), Some(name)) = (target.parent(), target.file_name())
        && existing(parent)?.is_some_and(|metadata| metadata.is_dir())
    {
        let entries = fs::read_dir(parent).map_err(|error| Error::io(error, parent))?;
        for (index, entry) in entries.enumerate() {
            if index % 128 == 0 {
                control.check()?;
            }
            let entry = entry.map_err(|error| Error::io(error, parent))?;
            if entry.path() != target
                && key(&entry.file_name().to_string_lossy()) == key(&name.to_string_lossy())
            {
                let path = entry.path();
                if existing(&path)?.is_some() && !result.iter().any(|item| item == target) {
                    result.push(target.to_owned());
                }
                break;
            }
        }
    }
    for path in reserved {
        if overlaps(target, path) && !result.iter().any(|item| overlaps(item, path)) {
            result.push(target.to_owned());
        }
    }
    Ok(result)
}

fn overlaps(first: &Path, second: &Path) -> bool {
    let first = key(&first.to_string_lossy());
    let second = key(&second.to_string_lossy());
    path_prefix(&first, &second) || path_prefix(&second, &first)
}

fn path_prefix(parent: &str, child: &str) -> bool {
    child == parent
        || parent == "/"
        || parent.ends_with(":/") && child.starts_with(parent)
        || child
            .strip_prefix(parent)
            .is_some_and(|tail| tail.starts_with('/'))
}

fn archive_binding(archive: &Archive, control: &Control) -> Result<[u8; 32]> {
    let mut digest = Sha256::new();
    feed_text(&mut digest, &archive.logical_name());
    digest.update([archive.format as u8, u8::from(archive.header_encrypted)]);
    digest.update(archive.warnings.to_le_bytes());
    feed_text(&mut digest, &archive.path.to_string_lossy());
    feed_text(&mut digest, archive.zip_encoding());
    digest.update((archive.parts.len() as u64).to_le_bytes());
    for part in &archive.parts {
        feed_text(&mut digest, &part.to_string_lossy());
    }
    digest.update((archive.stamps.len() as u64).to_le_bytes());
    for stamp in &archive.stamps {
        digest.update(stamp.size.to_le_bytes());
        feed_option_u64(&mut digest, stamp.modified);
        feed_option_u64(&mut digest, stamp.created);
        digest.update(stamp.changed.unwrap_or(i64::MIN).to_le_bytes());
        digest.update([u8::from(stamp.readonly)]);
        digest.update(stamp.id.to_le_bytes());
    }
    digest.update((archive.entries.len() as u64).to_le_bytes());
    for (index, entry) in archive.entries.iter().enumerate() {
        if index % 256 == 0 {
            control.check()?;
        }
        digest.update(entry.index.to_le_bytes());
        feed_text(&mut digest, &entry.path);
        feed_text(&mut digest, entry.raw_path());
        digest.update([match entry.kind {
            Kind::File => 0,
            Kind::Directory => 1,
        }]);
        feed_option_u64(&mut digest, entry.size);
        feed_option_u64(&mut digest, entry.packed_size);
        feed_option_u64(&mut digest, entry.modified);
        feed_option_u64(&mut digest, entry.created.map(std::num::NonZeroU64::get));
        feed_option_u64(&mut digest, entry.accessed.map(std::num::NonZeroU64::get));
        feed_option_text(
            &mut digest,
            entry.crc.map(|n| format!("{n:08X}")).as_deref(),
        );
        feed_text(&mut digest, &entry.method);
        digest.update([u8::from(entry.encrypted), u8::from(entry.link)]);
        digest.update(entry.attributes.to_le_bytes());
    }
    Ok(digest.finalize().into())
}

fn feed_text(digest: &mut Sha256, value: &str) {
    digest.update((value.len() as u64).to_le_bytes());
    digest.update(value.as_bytes());
}

fn feed_option_u64(digest: &mut Sha256, value: Option<u64>) {
    match value {
        Some(value) => {
            digest.update([1]);
            digest.update(value.to_le_bytes());
        }
        None => digest.update([0]),
    }
}

fn feed_option_text(digest: &mut Sha256, value: Option<&str>) {
    match value {
        Some(value) => {
            digest.update([1]);
            feed_text(digest, value);
        }
        None => digest.update([0]),
    }
}
