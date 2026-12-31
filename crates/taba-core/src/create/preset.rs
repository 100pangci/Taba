use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Preset {
    pub name: String,
    pub encrypted: bool,
    pub background: bool,
    pub directory: Option<PathBuf>,
    pub format: Format,
    pub level: Level,
    pub algorithm: Algorithm,
    pub test_after: bool,
    pub threads: Option<u32>,
    pub recovery_volumes: Option<u16>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub dictionary: Option<u64>,
    pub volume: Option<u64>,
    pub encrypt_names: bool,
    pub solid: bool,
    pub recovery_percent: Option<u8>,
    pub cache_dir: Option<PathBuf>,
}

/// Standalone exports never select a location, start a background job or
/// authorize a destructive operation. They record only the encryption intent.
impl Preset {
    const LIMIT: u64 = 64 * 1024;
    pub fn from_options(name: String, opts: &CreateOptions) -> Self {
        Self {
            name,
            format: opts.format,
            level: opts.level,
            encrypted: opts.password.is_some(),
            encrypt_names: opts.encrypt_names,
            dictionary: opts.dictionary,
            volume: opts.volume,
            solid: opts.solid,
            recovery_percent: opts.recovery_percent,
            recovery_volumes: opts.recovery_volumes,
            algorithm: opts.algorithm,
            test_after: opts.test_after,
            threads: opts.threads,
            include: opts.include.clone(),
            exclude: opts.exclude.clone(),
            ..Default::default()
        }
    }

    fn options(&self) -> CreateOptions {
        CreateOptions {
            format: self.format,
            level: self.level,
            dictionary: self.dictionary,
            volume: self.volume,
            encrypt_names: self.encrypt_names,
            solid: self.solid,
            recovery_percent: self.recovery_percent,
            recovery_volumes: self.recovery_volumes,
            algorithm: self.algorithm,
            test_after: self.test_after,
            threads: self.threads,
            include: self.include.clone(),
            exclude: self.exclude.clone(),
            cache_dir: self.cache_dir.clone(),
            ..Default::default()
        }
    }

    pub fn authorize(&self, password: Option<Secret>) -> Result<CreateOptions> {
        if (self.encrypted || self.encrypt_names) && password.is_none() {
            return Err(Error::msg(Code::PasswordRequired, "plan.password"));
        }
        let opts = CreateOptions {
            password,
            ..self.options()
        };
        opts.validate(Path::new("archive"))?;
        Ok(opts)
    }

    fn validate_portable(&self) -> Result<()> {
        if self.name.trim().is_empty()
            || self.name.trim() != self.name
            || self.name.chars().count() > 64
            || self.name.chars().any(char::is_control)
        {
            return Err(Error::option("settings.preset_name"));
        }
        if self.background
            || self.directory.is_some()
            || self.cache_dir.is_some()
            || self.encrypt_names && !self.encrypted
            || self.encrypted && (self.format == Format::Tar || self.format.tar_stream())
            || self
                .include
                .iter()
                .chain(&self.exclude)
                .any(|s| s.chars().any(char::is_control))
        {
            return Err(Error::option("preset.invalid"));
        }
        NameFilter::new(&self.include, &self.exclude)?;
        let opts = self.options();
        if opts.encrypt_names && !opts.format.capabilities(opts.level).header_encryption {
            return Err(Error::option("model.names"));
        }
        CreateOptions {
            encrypt_names: false,
            ..opts
        }
        .validate(Path::new("archive"))
    }

    pub fn import(path: &Path) -> Result<Self> {
        let absolute = normal(path)?;
        let path = absolute.as_path();
        let invalid = || Error::option("preset.invalid").at(path);
        let before = stamp(path)?;
        if before.size > Self::LIMIT || !existing(path)?.is_some_and(|m| m.is_file()) {
            return Err(invalid());
        }
        let mut buf = Vec::new();
        open_snapshot(path, &before)?
            .take(Self::LIMIT + 1)
            .read_to_end(&mut buf)
            .map_err(|e| Error::io(e, path))?;
        if buf.len() as u64 > Self::LIMIT || stamp(path)? != before {
            return Err(Error::msg(Code::Changed, "create.changed").at(path));
        }
        let preset: Self = serde_json::from_slice(&buf).map_err(|_| invalid())?;
        preset.validate_portable()?;
        Ok(preset)
    }

    pub fn export(&self, path: &Path) -> Result<()> {
        let portable = Self {
            background: false,
            directory: None,
            cache_dir: None,
            ..self.clone()
        };
        portable.validate_portable()?;
        let bytes =
            serde_json::to_vec_pretty(&portable).map_err(|_| Error::option("preset.invalid"))?;
        if bytes.len() as u64 > Self::LIMIT {
            return Err(Error::msg(Code::Limit, "preset.invalid"));
        }
        save_sidecar(path, None, &bytes)
    }
}
