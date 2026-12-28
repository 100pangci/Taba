use crate::{extract::unpack, *};
use std::{fs::File, io::Read, path::Path};
const LIMIT: usize = 256 * 1024;
const MAX_ITEM: u64 = 8 * 1024 * 1024;
pub struct Preview {
    pub name: String,
    pub text: String,
    pub encoding: String,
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
        return Err(Error::new(
            Code::Unsupported,
            "仅预览纯文本。不会启动程序、链接或外部查看器。",
        )
        .at(path));
    }
    Ok(())
}
fn decode(name: String, file: File, c: &Control) -> Result<Preview> {
    c.stage("读取纯文本", None)?;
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
        return Err(Error::new(Code::Unsupported, "检测到二进制数据，无法安全显示").at(&name));
    }
    let text = text
        .lines()
        .map(|l| safe_text(&l.replace('\t', "    ")))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Preview {
        name,
        text,
        encoding: format!(
            "{}{}",
            encoding.name(),
            if errors { " · 存在替换字符" } else { "" }
        ),
        truncated,
    })
}
pub fn preview_disk(path: &Path, c: &Control) -> Result<Preview> {
    allowed(path)?;
    if !existing(path)?.is_some_and(|m| m.is_file()) {
        return Err(Error::invalid("只能查看普通文本文件"));
    }
    decode(
        path.display().to_string(),
        File::open(path).map_err(|e| Error::io(e, path))?,
        c,
    )
}
pub fn preview_entry(
    a: &Archive,
    path: &str,
    password: Option<&str>,
    c: &Control,
) -> Result<Preview> {
    allowed(Path::new(path))?;
    let selected = extract::map_with_control(
        a,
        &Selection {
            base: String::new(),
            entries: vec![path.to_string()],
        },
        Some(c),
    )?;
    if selected.len() != 1 {
        return Err(Error::invalid("请选择一个文本文件"));
    }
    let entry = &a.entries[selected[0].index as usize];
    if entry.dir() || entry.size.is_none_or(|v| v > MAX_ITEM) {
        return Err(Error::new(
            Code::Limit,
            "预览限 8 MiB 以内的普通文件，显示前 256 KiB",
        ));
    }
    Stage::scratch(&std::env::temp_dir(), |tmp| {
        unpack(a, &[entry.index], tmp, password, c)?;
        decode(
            entry.path.clone(),
            tmp.open_owned(&tmp.path().join(entry.index.to_string()), false)?,
            c,
        )
    })
}
