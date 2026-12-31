use super::*;

/// Proof returned by the archive transaction *after* reopening its published
/// output and comparing both identity and digest with the verified candidate.
/// Never obtain this proof by opening the destination after commit returns.
pub(super) struct Publication {
    path: PathBuf,
    version: Stamp,
    digest: [u8; 32],
}

impl Publication {
    pub(super) fn publish(
        update: &UpdatePlan,
        archive: &Archive,
        overwrite: bool,
        control: &Control,
    ) -> Result<(Report, Self)> {
        let mut proof = None;
        let report = update.commit_checked(
            archive,
            overwrite,
            control,
            || Ok(()),
            |version, digest| {
                proof = digest.map(|digest| Self {
                    path: archive.path.clone(),
                    version: version.clone(),
                    digest,
                });
            },
        )?;
        match proof {
            Some(receipt) => Ok((report, receipt)),
            None => Err(attach_partial(
                Error::msg(Code::Changed, "update.verify").at(&archive.path),
                report,
            )),
        }
    }

    pub(super) fn verify(&self, control: &Control) -> Result<()> {
        if source_digest(&self.path, &self.version, control)? != self.digest {
            return Err(Error::msg(Code::Changed, "update.verify").at(&self.path));
        }
        Ok(())
    }

    /// The source may be in a different nested branch. Replay its own
    /// decoders on the exact version we just wrote, never the target's view.
    pub(super) fn reopen(&self, original: &Archive, control: &Control) -> Result<Arc<Archive>> {
        if original.path != self.path {
            return Err(Error::msg(Code::Changed, "update.verify").at(&original.path));
        }
        let encodings = original.encoding_chain();
        let codec = |depth: usize| encodings.get(depth).map_or("auto", String::as_str);
        let outer = list(&self.path, None, control)?;
        if outer.stamps.first() != Some(&self.version) {
            return Err(Error::msg(Code::Changed, "update.verify").at(&self.path));
        }
        self.verify(control)?;
        let mut current = Arc::new(outer.decoded(codec(0), control)?);
        for (depth, member) in original.chain.iter().enumerate() {
            control.check()?;
            let inner = current.enter(&member.path, None, control)?;
            if current.format == Format::Zip && inner.chain.last() != Some(member) {
                return Err(Error::msg(Code::Changed, "update.verify").at(&self.path));
            }
            current = Arc::new(inner.decoded(codec(depth + 1), control)?);
        }
        Ok(current)
    }

    pub(super) fn check_removal(&self, change: &ArchiveChange) -> Result<()> {
        if change.source_digest() != self.digest {
            return Err(Error::msg(Code::Changed, "update.verify").at(&self.path));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removal_cannot_inherit_a_later_archive_even_with_equal_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let path = root.join("outer.zip");
        let original = root.join("source.txt");
        let extra = root.join("other.txt");
        fs::write(&original, b"keep the source").unwrap();
        fs::write(&extra, b"delivered").unwrap();
        let c = Control::default();
        create(&path, &[original], &CreateOptions::default(), &c).unwrap();
        let a = list(&path, None, &c).unwrap();
        let update = UpdatePlan::append_named(&a, "", &[extra], None, &c).unwrap();
        let (_, publication) = Publication::publish(&update, &a, false, &c).unwrap();
        let current = publication.reopen(&a, &c).unwrap();
        assert_eq!(current.entries.len(), 2);
        let candidate = root.join("new.zip");
        fs::copy(&path, &candidate).unwrap();
        fs::rename(&path, root.join("delivered.zip")).unwrap();
        fs::rename(candidate, &path).unwrap();
        assert!(matches!(publication.reopen(&a,&c),Err(e) if e.code==Code::Changed));
        assert!(publication.verify(&c).is_err());
        assert_eq!(list(&path, None, &c).unwrap().entries.len(), 2);
    }
}
