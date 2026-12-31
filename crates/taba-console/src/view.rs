//! Read a bounded page from a regular file or a single archive member.
use super::*;
use std::sync::Arc;
use taba_core::viewer::{Checksums, PageRequest, PictureInfo, SeekTo, Viewer};

#[derive(Args)]
pub struct Options {
    #[arg(help=help_text("cli.view_source"))]
    path: PathBuf,
    #[arg(long,help=help_text("cli.view_entry"))]
    entry: Option<String>,
    #[arg(long,requires="entry", help=help_text("cli.inner"))]
    inner: Vec<String>,
    #[arg(long, requires="inner",value_parser=["auto","utf-8","gbk","cp936","gb18030","cp932","cp437"],ignore_case=true,help=help_text("cli.inner_encoding"))]
    inner_encoding: Vec<String>,
    #[arg(long, requires="entry", value_parser=["auto","utf-8","gbk","cp936","gb18030","cp932","cp437"],ignore_case=true,help=help_text("zip.encoding"))]
    encoding: Option<String>,
    #[arg(long,requires="entry",help=help_text("cli.stdin"))]
    password_stdin: bool,
    #[arg(long,help=help_text("cli.json"))]
    json: bool,
    #[arg(long,conflicts_with="hex",help=help_text("cli.text_codec"))]
    content_encoding: Option<String>,
    #[arg(long,conflicts_with_all=["find","offset","hex"],value_parser=clap::value_parser!(u64).range(1..),help=help_text("cli.view_line"))]
    line: Option<u64>,
    #[arg(long,conflicts_with="find",help=help_text("cli.view_offset"))]
    offset: Option<u64>,
    #[arg(long,conflicts_with="hex",help=help_text("cli.view_find"))]
    find: Option<String>,
    #[arg(long,help=help_text("cli.view_hex"))]
    hex: bool,
    #[arg(long,conflicts_with="hex",value_parser=clap::value_parser!(u16).range(1..=1024),help=help_text("cli.view_wrap"))]
    wrap: Option<u16>,
    #[arg(long,default_value_t=32, value_parser=clap::value_parser!(u16).range(1..=1024),help=help_text("cli.view_rows"))]
    rows: u16,
    #[arg(long,help=help_text("cli.view_hash"))]
    checksum: bool,
    #[arg(long,help=help_text("cli.view_compare"))]
    compare: Option<String>,
}

#[derive(Serialize)]
pub(super) struct Output {
    name: String,
    size: u64,
    staged: bool,
    encoding: String,
    replacements: bool,
    offset: u64,
    next: u64,
    hit: Option<u64>,
    lines: Vec<String>,
    image: Option<PictureInfo>,
    checksums: Option<Checksums>,
    matches: Option<bool>,
}

impl Options {
    fn open(&self, c: &Control) -> Result<Viewer> {
        let Some(path) = &self.entry else {
            return Viewer::disk(&self.path, c);
        };
        let source = Source {
            archive: self.path.clone(),
            inner: self.inner.clone(),
            encoding: self.encoding.clone(),
            common: Common {
                #[cfg(any(windows, target_os = "linux"))]
                background: false,
                #[cfg(any(windows, target_os = "linux"))]
                request_id: None,
                password_stdin: self.password_stdin,
                json: self.json,
            },
        };
        let (archive, pass) = read_with_names(&source, &self.inner_encoding, c)?;
        Viewer::entry(
            Arc::new(archive),
            path,
            pass.as_deref().map(String::as_str),
            c,
        )
    }

    pub(super) fn run(self, c: &Control) -> Result<Response> {
        let input = self.open(c)?;
        // Hex is also the recovery path for corrupt or oversized images.
        let image = if self.hex || self.content_encoding.is_some() {
            None
        } else {
            input.picture_info(c)?
        };
        let text = self.content_encoding.is_some()
            || self.line.is_some()
            || self.find.is_some()
            || self.wrap.is_some();
        let hex = self.hex || (!text && (image.is_some() || input.looks_binary(c)?));
        let seek = if let Some(query) = self.find {
            SeekTo::Find { from: 0, query }
        } else if let Some(line) = self.line {
            SeekTo::Line(line)
        } else {
            SeekTo::Offset(self.offset.unwrap_or(0))
        };
        let request = PageRequest {
            seek,
            encoding: self
                .content_encoding
                .filter(|s| !s.eq_ignore_ascii_case("auto")),
            rows: usize::from(self.rows),
            wrap: self.wrap.map(usize::from),
            hex,
        };
        let page = input.page(&request, c)?;
        let checksums = (self.checksum || self.compare.is_some())
            .then(|| input.checksums(c))
            .transpose()?;
        let matches = self
            .compare
            .as_deref()
            .zip(checksums.as_ref())
            .map(|(reference, sums)| sums.matches(reference))
            .transpose()?;
        let view = Output {
            name: input.name().to_owned(),
            size: input.size(),
            staged: input.staged(),
            encoding: page.encoding,
            replacements: page.replacements,
            offset: page.offset,
            next: page.next,
            hit: page.hit,
            lines: page.lines,
            image,
            checksums,
            matches,
        };
        Ok(Response {
            data: Payload::View(Box::new(view)),
            partial: false,
        })
    }
}
impl Output {
    pub(super) fn print(&self, w: &mut impl Write, lang: Language) -> io::Result<()> {
        writeln!(
            w,
            "{}  ·  {}  ·  {}{}  ·  {}…{}",
            safe_text(&self.name),
            size(self.size),
            safe_text(&self.encoding),
            if self.replacements {
                lang.text("preview.replacement")
            } else {
                ""
            },
            self.offset,
            self.next
        )?;
        if self.staged {
            writeln!(w, "{}", lang.text("viewer.staged"))?;
        }
        if let Some(info) = &self.image {
            writeln!(
                w,
                "{}  {} × {}  {}",
                safe_text(&info.format),
                info.width,
                info.height,
                safe_text(&info.detail)
            )?;
        }
        for line in &self.lines {
            writeln!(w, "{}", safe_text(line))?;
        }
        if let Some(sums) = &self.checksums {
            writeln!(
                w,
                "CRC32    {}\nMD5      {}\nSHA-256  {}",
                sums.crc32, sums.md5, sums.sha256
            )?;
        }
        if let Some(equal) = self.matches {
            writeln!(
                w,
                "{}",
                lang.text(if equal {
                    "viewer.equal"
                } else {
                    "viewer.different"
                })
            )?;
        }
        Ok(())
    }
}
