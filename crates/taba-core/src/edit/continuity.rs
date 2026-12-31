//! A proof is tied to one immutable checkout record. Only a verified
//! single-member replacement may advance it. Never rewrite sibling records:
//! their editor, pending prompts and baseline still belong to that checkout.
use super::*;
use sha2::{Digest, Sha256};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Proof {
    // Only the publishing checkout may complete a lost manifest update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    saved: Option<[u8; 32]>,
    manifest: [u8; 32],
    revision: Stamp,
    version: Stamp,
    digest: [u8; 32],
}

pub(super) struct Continuity {
    _lock: fs::File,
    store: Store,
    path: PathBuf,
    before: Option<Stamp>,
    proofs: Vec<Proof>,
}

fn key(copy: &Copy) -> Result<[u8; 32]> {
    Ok(Sha256::digest(encoded(&copy.record)?).into())
}

// A document inside a replaced container, or a container of the edited
// document, is not an independent sibling. Compare whole member paths.
fn independent(a: &Record, b: &Record) -> bool {
    a.chain
        .iter()
        .chain([&a.member])
        .zip(b.chain.iter().chain([&b.member]))
        .any(|(x, y)| x.path != y.path)
}

impl Continuity {
    pub(super) fn lock(copy: &Copy, c: &Control) -> Result<Self> {
        let store = Store::open(copy.folder.parent().ok_or_else(bad)?)?;
        // Fixed shards bound lock/ledger storage even after all copies are
        // discarded. Hash collisions only serialize unrelated commits.
        let shard = Sha256::digest(copy.record.source.as_os_str().as_encoded_bytes())[0] % 16;
        let path = store.root.join(format!("history-{shard:02}.json"));
        let lock = lock_sidecar(&path, c)?;
        let before = existing(&path)?.map(|_| stamp(&path)).transpose()?;
        let proofs = if let Some(s) = &before {
            if s.size > MAX_RECORD {
                return Err(bad());
            }
            let mut bytes = Vec::new();
            open_snapshot(&path, s)?
                .take(MAX_RECORD + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 != s.size || stamp(&path)? != *s {
                return Err(bad());
            }
            serde_json::from_slice(&bytes).map_err(|_| bad())?
        } else {
            Vec::new()
        };
        Ok(Self {
            _lock: lock,
            store,
            path,
            before,
            proofs,
        })
    }

    fn proof(&self, copy: &Copy) -> Result<Option<&Proof>> {
        let manifest = key(copy)?;
        let mut matches = self
            .proofs
            .iter()
            .filter(|p| p.manifest == manifest && p.revision == copy.revision);
        let found = matches.next();
        if matches.next().is_some() {
            return Err(bad());
        }
        Ok(found)
    }

    pub(super) fn published(&self, copy: &Copy) -> Result<Option<[u8; 32]>> {
        Ok(self.proof(copy)?.and_then(|p| p.saved))
    }

    pub(super) fn resolve(
        &self,
        copy: &Copy,
        verify: bool,
        c: &Control,
    ) -> Result<(Archive, [u8; 32])> {
        let r = &copy.record;
        let proof = self.proof(copy)?;
        let (version, digest) =
            proof.map_or((&r.original, r.archive_hash), |p| (&p.version, p.digest));
        if stamp(&r.source)? != *version || source_digest(&r.source, version, c)? != digest {
            return Err(Error::msg(Code::Changed, "update.changed").at(&r.source));
        }
        let a = copy.reopen(c)?;
        if a.stamps[0] != *version {
            return Err(changed());
        }
        let e = a.member(&r.member.path, c)?;
        if proof.is_none() && (a.chain != r.chain || e.index != r.member.index) {
            return Err(changed());
        }
        if proof.is_some() || verify {
            // Every intervening update verified retained bytes and metadata
            // at each layer. Independently bind the newly resolved leaf to
            // the plaintext baseline, including entries without a CRC.
            a.writable(c)?;
            let size = e.size.filter(|n| *n <= LIMIT).ok_or_else(limit)?;
            Stage::scratch(&self.store.root, |tmp| {
                tmp.reserve(Some(size))?;
                extract::unpack(&a, &[e.index], tmp, None, c)?;
                let file = tmp.open_owned(&tmp.path().join(e.index.to_string()), false)?;
                if extract::hash_open(&file, c)?
                    != proof.and_then(|p| p.saved).unwrap_or(r.baseline)
                {
                    return Err(changed());
                }
                Ok(())
            })?;
        }
        Ok((a, digest))
    }

    // Called only after commit_checked verified the published inode and
    // digest. Compact by active record, never by elapsed time or file name.
    pub(super) fn advance(
        &self,
        snapshot: &Snapshot,
        writer: &Record,
        version: &Stamp,
        digest: [u8; 32],
        c: &Control,
    ) -> Result<()> {
        let mut next = vec![Proof {
            saved: Some(snapshot.digest),
            manifest: key(&snapshot.copy)?,
            revision: snapshot.copy.revision.clone(),
            version: version.clone(),
            digest,
        }];
        for copy in self.store.inventory(c)?.copies {
            c.check()?;
            let r = &copy.record;
            let prior = self.proof(&copy)?;
            let (old, hash) =
                prior.map_or((&r.original, r.archive_hash), |p| (&p.version, p.digest));
            let (target, sum) = if r.source == writer.source {
                if r.read_only
                    || r.encodings != writer.encodings
                    || *old != writer.original
                    || hash != writer.archive_hash
                    || !independent(writer, r)
                {
                    continue;
                }
                (version, digest)
            } else if prior.is_some() {
                (old, hash)
            } else {
                continue;
            };
            next.push(Proof {
                saved: prior.and_then(|p| p.saved),
                manifest: key(&copy)?,
                revision: copy.revision,
                version: target.clone(),
                digest: sum,
            });
        }
        let bytes = serde_json::to_vec(&next).map_err(|_| bad())?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(limit());
        }
        save_sidecar(&self.path, self.before.as_ref(), &bytes)
    }
}
