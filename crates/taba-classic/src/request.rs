//! One immutable plan is derived from the top sheet. Both surfaces use it at
//! submission. The serializable view deliberately cannot contain a credential.
use crate::*;
use crate::{
    actions::{advanced_options, format_and_level},
    interaction::POLICIES,
};

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "command", rename_all = "lowercase")]
pub enum Review {
    Add {
        #[serde(default, skip_serializing_if = "is_false")]
        background: bool,
        directory: PathBuf,
        sources: Vec<PathBuf>,
        output: PathBuf,
        format: Format,
        level: Level,
        method: &'static str,
        dictionary: Option<u64>,
        volume: Option<u64>,
        encrypted: bool,
        encrypt_names: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        solid: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        recovery_percent: Option<u8>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_dir: Option<PathBuf>,
    },
    Extract {
        #[serde(default, skip_serializing_if = "is_false")]
        background: bool,
        source: PathBuf,
        request: ExtractRequest,
    },
    Delete {
        source: PathBuf,
        request: DeleteRequest,
    },
}
/// Resolve the destination once with the same rules for preview and commit.
/// In particular, a manually typed stem gains the chosen format's extension.
pub(super) fn create_destination(d: &Dialog, format: Format) -> Result<PathBuf> {
    let name = d.get("name");
    if name.is_empty() {
        return Err(Error::invalid("请填写压缩包文件名"));
    }
    validate_component(name)?;
    if d.get("path").is_empty() {
        return Err(Error::invalid("请填写保存位置"));
    }
    let mut output = normal(&resolve_input(
        &resolve_input(&d.directory, d.get("path")),
        name,
    ))?;
    if output.extension().is_none() {
        output.set_extension(format.extension());
    }
    validate_component(
        output
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default(),
    )?;
    Ok(output)
}
impl Ui {
    pub(super) fn form_operation(&self) -> Result<Operation> {
        let missing = || Error::invalid("当前没有待确认的写入请求");
        let d = self
            .dialogs
            .iter()
            .rev()
            .find(|d| !matches!(d.sheet, Sheet::Confirm | Sheet::ConfirmOverwrite))
            .ok_or_else(missing)?;
        match &d.sheet {
            Sheet::Add { sources } => {
                let (format, level) = format_and_level(d);
                let options = advanced_options(&d.advanced, format, level, &d.directory)?;
                let output = create_destination(d, format)?;
                options.validate(&output)?;
                Ok(Operation::Create(output, sources.clone(), options))
            }
            Sheet::Extract { arc, scopes } => {
                if d.get("path").is_empty() {
                    return Err(Error::invalid("请填写目的地"));
                }
                let dest = normal(&resolve_input(&d.directory, d.get("path")))?;
                if !d.range_ready() {
                    return Err(Error::invalid("请等待提取范围核对完成"));
                }
                let selection = scopes
                    .get(d.index("scope"))
                    .ok_or_else(missing)?
                    .selection
                    .as_ref()
                    .clone();
                let conflict = POLICIES[d.index("conflict")];
                Ok(Operation::Extract(
                    arc.clone(),
                    ExtractRequest {
                        selection,
                        dest,
                        conflict,
                    },
                ))
            }
            Sheet::Delete { arc, req, .. } => Ok(Operation::Delete(arc.clone(), req.clone())),
            _ => Err(missing()),
        }
    }
    pub fn review(&self) -> Result<Review> {
        let background = self
            .dialogs
            .iter()
            .rev()
            .find(|d| matches!(d.sheet, Sheet::Add { .. } | Sheet::Extract { .. }))
            .is_some_and(|d| d.index("background") == 1);
        Ok(match self.form_operation()? {
            Operation::Create(output, sources, o) => Review::Add {
                background,
                directory: sources
                    .first()
                    .and_then(|p| p.parent())
                    .map(Path::to_owned)
                    .unwrap_or_else(|| self.current_dir()),
                sources,
                output,
                format: o.format,
                level: o.level,
                method: crate::actions::method_label(o.format, o.level),
                dictionary: o.dictionary,
                volume: o.volume,
                encrypted: o.password.is_some(),
                encrypt_names: o.encrypt_names,
                solid: o.solid,
                recovery_percent: o.recovery_percent,
                cache_dir: o.cache_dir.clone(),
            },
            Operation::Extract(a, request) => Review::Extract {
                background,
                source: a.path.clone(),
                request,
            },
            Operation::Delete(a, request) => Review::Delete {
                source: a.path.clone(),
                request,
            },
            _ => return Err(Error::invalid("此命令没有写入请求")),
        })
    }
}
