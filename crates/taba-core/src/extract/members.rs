//! Whole-archive opt-ins are distinct from conflicts with existing disk files.
//! Source indices never change. Staging still uses numeric names exclusively.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberPolicy {
    KeepBoth,
    SkipDuplicates,
    SkipLinks,
}

#[derive(Debug, serde::Serialize)]
pub struct MemberPlan {
    pub mapped: Vec<Mapping>,
    pub skipped: Vec<Member>,
    pub renamed: Vec<(Member, String)>,
}

impl MemberPolicy {
    pub fn choices(format: Format) -> &'static [Self] {
        match format {
            Format::Nsis => &[Self::KeepBoth, Self::SkipDuplicates],
            Format::Lzh => &[Self::SkipLinks],
            _ => &[],
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::KeepBoth => "extract.keep_both",
            Self::SkipDuplicates => "extract.first_only",
            Self::SkipLinks => "extract.skip_links",
        }
    }
    pub fn plan(self, archive: &Archive, c: &Control) -> Result<MemberPlan> {
        if !Self::choices(archive.format).contains(&self) {
            return Err(Error::option("extract.policy_scope"));
        }
        let mut reserved = HashSet::new();
        let mut budget = IndexBudget::default();
        for (i, e) in archive.entries.iter().enumerate() {
            c.check()?;
            if i != e.index as usize {
                return Err(Error::msg(Code::Ambiguous, "extract.ambiguity").at(&e.path));
            }
            if self == Self::SkipLinks && link_record(e) {
                continue;
            }
            IndexBudget::path_depth(&e.path)?;
            if e.link {
                return Err(Error::msg(Code::UnsafePath, "extract.link").at(&e.path));
            }
            relative(&e.path)?;
            let mut name = e.path.as_str();
            while !name.is_empty() {
                let k = key(name);
                budget.charge(k.len())?;
                if !reserved.insert(k) {
                    break;
                }
                name = parent_entry(name);
            }
        }
        let mut mapped = Vec::new();
        let mut skipped = Vec::new();
        let mut renamed = Vec::new();
        let mut seen = HashSet::new();
        let mut serial = HashMap::new();
        for e in &archive.entries {
            c.check()?;
            let source = || Member {
                index: e.index,
                path: e.path.clone(),
            };
            if self == Self::SkipLinks && link_record(e) {
                skipped.push(source());
                continue;
            }
            let mut output = e.path.clone();
            // Resolve only exact repeated regular files. Directory aliases,
            // file/directory overlaps and case collisions still fail validation.
            if !e.dir() && !seen.insert(&e.path) {
                match self {
                    Self::SkipLinks => {
                        return Err(Error::msg(Code::Ambiguous, "extract.ambiguity").at(&e.path));
                    }
                    Self::SkipDuplicates => {
                        skipped.push(source());
                        continue;
                    }
                    Self::KeepBoth => {
                        let leaf = Path::new(leaf(&e.path));
                        let stem = leaf
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .ok_or_else(|| Error::option("extract.ambiguity"))?;
                        let ext = leaf
                            .extension()
                            .map(|s| format!(".{}", s.to_string_lossy()))
                            .unwrap_or_default();
                        let n = serial.entry(&e.path).or_insert(1u32);
                        loop {
                            c.check()?;
                            *n += 1;
                            output =
                                join_entry(parent_entry(&e.path), &format!("{stem} ({n}){ext}"));
                            relative(&output)?;
                            if reserved.insert(key(&output)) {
                                break;
                            }
                        }
                        renamed.push((source(), output.clone()));
                    }
                }
            }
            mapped.push(Mapping {
                index: e.index,
                output,
            });
        }
        check_paths(
            mapped
                .iter()
                .map(|m| (&archive.entries[m.index as usize], m.output.as_str())),
            Some(c),
        )?;
        if mapped.is_empty() {
            return Err(Error::option("extract.policy_scope"));
        }
        Ok(MemberPlan {
            mapped,
            skipped,
            renamed,
        })
    }
}

// LHA encodes Unix symlinks as -lhd- records with name|target.
// Some SDKs expose these as zero-length directories without a link flag.
// The target is never interpreted or opened.
fn link_record(e: &Entry) -> bool {
    e.link
        || (e.dir()
            && e.method.as_ref() == "-lhd-"
            && e.size == Some(0)
            && e.path
                .split_once('|')
                .is_some_and(|(name, target)| !name.is_empty() && !target.is_empty()))
}

impl MemberPlan {
    pub fn summary(&self) -> MappingSummary {
        let examples = self
            .renamed
            .iter()
            .map(|(e, out)| format!("#{} {} → {out}", e.index, e.path))
            .chain(
                self.skipped
                    .iter()
                    .map(|e| format!("#{} {}", e.index, e.path)),
            )
            .take(8)
            .collect();
        MappingSummary {
            count: self.mapped.len(),
            examples,
        }
    }
}
