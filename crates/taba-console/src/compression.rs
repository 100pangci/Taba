//! CLI parsing only. All format and preset validation lives in taba-core.
use super::*;

#[derive(Args)]
pub struct CreateFlags {
    #[arg(long,requires="delete_sources",conflicts_with_all=["export_preset","confirm_delete"],help=help_text("cli.delete_plan"))]
    pub(super) plan: bool,
    #[arg(long,conflicts_with="export_preset",help=help_text("cli.delete_sources"))]
    #[cfg_attr(any(windows, target_os = "linux"), arg(conflicts_with = "background"))]
    pub(super) delete_sources: bool,
    #[arg(long,requires="delete_sources",help=help_text("cli.confirm_delete"))]
    pub(super) confirm_delete: Option<String>,
    #[arg(long, value_parser=["auto","deflate","deflate64","bzip2","lzma","lzma2","ppmd"],ignore_case=true,help=help_text("cli.algorithm"))]
    algorithm: Option<String>,
    #[arg(long,help=help_text("cli.threads"))]
    threads: Option<u32>,
    #[arg(long,help=help_text("cli.rev"))]
    recovery_volumes: Option<u16>,
    #[arg(long,help=help_text("cli.sfx"))]
    pub(super) sfx: bool,
    #[arg(long,help=help_text("cli.test_after"))]
    test_after: bool,
    #[arg(long,help=help_text("cli.include"))]
    include: Vec<String>,
    #[arg(long,help=help_text("cli.exclude"))]
    exclude: Vec<String>,
    #[arg(long,conflicts_with_all=["format","level","dict_size","volume_size","encrypt_names","recovery_percent","solid","cache_dir","algorithm","threads","recovery_volumes","include","exclude","sfx"],help=help_text("cli.preset"))]
    preset: Option<PathBuf>,
    #[arg(long,help=help_text("cli.export_preset"))]
    #[cfg_attr(any(windows, target_os = "linux"), arg(conflicts_with = "background"))]
    pub(super) export_preset: Option<PathBuf>,
}

impl CreateFlags {
    pub(super) fn configure(&self, opts: &mut CreateOptions) -> Result<()> {
        if let Some(path) = &self.preset {
            *opts = Preset::import(path)?.authorize(opts.password.take())?;
        } else {
            if let Some(method) = &self.algorithm {
                opts.algorithm = opts
                    .format
                    .algorithms(opts.level)
                    .iter()
                    .find(|m| m.name().eq_ignore_ascii_case(method))
                    .copied()
                    .ok_or_else(|| Error::option("model.algorithm"))?;
            }
            opts.threads = self.threads;
            opts.recovery_volumes = self.recovery_volumes;
            opts.sfx = self.sfx;
            opts.include.clone_from(&self.include);
            opts.exclude.clone_from(&self.exclude);
        }
        opts.test_after |= self.test_after;
        Ok(())
    }
}
