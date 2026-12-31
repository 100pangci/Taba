use super::*;

/// No serialization of the plan itself. Reopening a CLI preview rebuilds
/// the complete source inventory before comparing its confirmation ID.
pub struct CreationWithRemoval {
    output: PathBuf,
    sources: Vec<PathBuf>,
    options: CreateOptions,
    removal: RetirementPlan,
    preview: RetirementPreview,
}
impl CreationWithRemoval {
    pub fn plan(
        output: &Path,
        sources: &[PathBuf],
        opts: &CreateOptions,
        c: &Control,
    ) -> Result<Self> {
        let mut output = normal(output)?;
        opts.validate(&output)?;
        if output.extension().is_none() {
            output.set_extension(opts.output_extension());
        }
        check_new_name(&output, opts.volume.is_some(), c)?;
        let sources = sources
            .iter()
            .map(|path| normal(path))
            .collect::<Result<Vec<_>>>()?;
        if sources.iter().any(|path| output.starts_with(path)) {
            return Err(Error::msg(Code::UnsafePath, "extract.self").at(output));
        }
        let mut removal = RetirementPlan::new(&sources, c)?;
        removal.set_filter(&opts.include, &opts.exclude, c)?;
        let preview = removal.preview();
        if preview.items().is_empty() {
            return Err(Error::option("create.filter_empty"));
        }
        let mut options = opts.clone();
        options.test_after = true;
        Ok(Self {
            output,
            sources,
            options,
            removal,
            preview,
        })
    }
    pub fn output(&self) -> &Path {
        &self.output
    }
    pub fn items(&self) -> &[RetirementItem] {
        self.preview.items()
    }
    pub fn confirmation_id(&self) -> Result<String> {
        let id = self.removal.confirmation_id();
        let preset = Preset::from_options(String::new(), &self.options);
        let spec = serde_json::to_vec(&(id, &self.output, &preset))
            .map_err(|_| Error::option("create.source"))?;
        Ok(sha256_hex(&spec))
    }
    pub fn commit(
        self,
        allow: bool,
        expected_rar: Option<&Path>,
        c: &Control,
        verify: impl Fn(&Control) -> Result<()>,
    ) -> Result<Report> {
        if !allow {
            return Err(Error::msg(Code::Conflict, "create.confirm_remove"));
        }
        let delivered = create_guarded(
            &self.output,
            &self.sources,
            &self.options,
            c,
            expected_rar,
            verify,
        )?;
        if delivered.is_partial() || delivered.completed.is_empty() {
            return Ok(delivered);
        }
        let first = Path::new(&delivered.completed[0]);
        let proof = self.removal.verify(
            first,
            self.options.password.as_deref().map(String::as_str),
            &delivered,
            c,
        )?;
        self.removal.finish(self.preview, proof, true, c)
    }
}
