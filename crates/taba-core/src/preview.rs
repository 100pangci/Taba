//! Compatibility text-prefix API. F4 and the CLI use the paged viewer directly.
use crate::*;
use std::{fs::File, io::Read, path::Path};
const LIMIT: usize = 256 * 1024;
const MAX_ITEM: u64 = viewer::CONFIRM_STAGE;
pub struct Preview {
    pub name: String,
    pub text: String,
    pub encoding: String,
    pub replacements: bool,
    pub truncated: bool,
}
fn allowed(path: &Path) -> Result<()> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(
        ext.as_str(),
        "txt"
            | "md"
            | "log"
            | "cfg"
            | "conf"
            | "inf"
            | "csv"
            | "ini"
            | "json"
            | "yaml"
            | "yml"
            | "xml"
            | "toml"
            | "rs"
            | "c"
            | "h"
            | "cpp"
            | "css"
            | "html"
            | "tsv"
            | "srt"
            | "rst"
            | ""
    ) {
        return Err(Error::msg(Code::Unsupported, "preview.text").at(path));
    }
    Ok(())
}
fn decode(name: String, file: &mut File, c: &Control) -> Result<Preview> {
    c.begin("stage.preview", None)?;
    let mut buf = Vec::new();
    file.take((LIMIT + 1) as u64).read_to_end(&mut buf)?;
    let truncated = buf.len() > LIMIT;
    buf.truncate(LIMIT);
    let (encoding, skip) = encoding_rs::Encoding::for_bom(&buf).unwrap_or((encoding_rs::UTF_8, 0));
    let (text, errors) = encoding.decode_without_bom_handling(&buf[skip..]);
    if text
        .chars()
        .filter(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        .count()
        > 4
        || text.contains('\0')
    {
        return Err(Error::msg(Code::Unsupported, "preview.binary").at(&name));
    }
    let text = text
        .lines()
        .map(|l| safe_text(&l.replace('\t', "    ")))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Preview {
        name,
        text,
        encoding: encoding.name().into(),
        replacements: errors,
        truncated,
    })
}
pub fn preview_disk(path: &Path, c: &Control) -> Result<Preview> {
    allowed(path)?;
    viewer::Viewer::disk(path, c)?
        .read_checked(c, |file| decode(path.display().to_string(), file, c))
}
pub fn preview_entry(
    a: &Archive,
    path: &str,
    password: Option<&str>,
    c: &Control,
) -> Result<Preview> {
    allowed(Path::new(path))?;
    let entry = a.member(path, c)?;
    if entry.size.is_none_or(|v| v > MAX_ITEM) {
        return Err(Error::msg(Code::Limit, "preview.limit"));
    }
    let mut layer = a.stage_member(entry, Some(MAX_ITEM), password, c)?;
    layer.pin(entry)?;
    let preview = decode(entry.path.clone(), &mut layer.open()?, c)?;
    layer.open()?;
    a.check_source_with(c)?;
    Ok(preview)
}
