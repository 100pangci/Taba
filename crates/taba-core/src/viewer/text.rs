use super::Viewer;
use crate::{Control, Error, Result, safe_text};
use encoding_rs::{
    BIG5, Encoding, GB18030, GBK, SHIFT_JIS, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252,
};
use std::{
    collections::{HashMap, VecDeque},
    io::{Read, Seek, SeekFrom},
};

const READ_BUFFER: usize = 64 * 1024;
const MAX_ROWS: usize = 1024;
const MAX_ROW_CHARS: usize = 4096;
const MAX_FIND_BYTES: usize = 64 * 1024;
const MAX_LINE_POINTS: usize = 4096;
const MAX_PAGE_POINTS: usize = 512;
const MAX_SCAN_POINTS: usize = 4096;
const INITIAL_SCAN_STRIDE: u64 = 64 * 1024;

#[derive(Clone, Debug)]
pub struct PageRequest {
    pub encoding: Option<String>,
    pub hex: bool,
    pub seek: SeekTo,
    pub rows: usize,
    pub wrap: Option<usize>,
}

impl Default for PageRequest {
    fn default() -> Self {
        Self {
            encoding: None,
            hex: false,
            seek: SeekTo::default(),
            rows: 100,
            wrap: None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum SeekTo {
    Offset(u64),
    Line(u64),
    Before(u64),
    Find { from: u64, query: String },
}

impl Default for SeekTo {
    fn default() -> Self {
        Self::Offset(0)
    }
}

#[derive(Clone, Debug)]
pub struct Page {
    pub encoding: String,
    pub replacements: bool,
    pub offset: u64,
    pub next: u64,
    pub lines: Vec<String>,
    pub hit: Option<u64>,
    pub plain: String,
}

#[derive(Clone)]
struct Codec {
    encoding: &'static Encoding,
    bom_len: u64,
}

impl Codec {
    fn name(&self) -> String {
        self.encoding.name().to_owned()
    }
}

#[derive(Clone)]
struct LinePoint {
    encoding: String,
    line: u64,
    offset: u64,
}

#[derive(Clone)]
struct PagePoint {
    encoding: String,
    start: u64,
    next: u64,
    line: u64,
    rows: usize,
    wrap: usize,
}

#[derive(Clone, Copy)]
struct PageBounds {
    rows: usize,
    size: u64,
    content_start: u64,
}

struct FindRequest<'a> {
    content_start: u64,
    from: u64,
    size: u64,
    query: &'a str,
}

struct BeforeRequest {
    target: u64,
    rows: usize,
    wrap: usize,
    content_start: u64,
    size: u64,
}

struct RenderRequest {
    start: u64,
    line: u64,
    rows: usize,
    wrap: usize,
    size: u64,
}

pub(super) struct TextIndex {
    line_points: Vec<LinePoint>,
    page_points: VecDeque<PagePoint>,
    line_stride: u64,
    scan_points: Vec<LinePoint>,
    scan_stride: u64,
}

impl Default for TextIndex {
    fn default() -> Self {
        Self {
            line_points: Vec::new(),
            page_points: VecDeque::new(),
            line_stride: 1,
            scan_points: Vec::new(),
            scan_stride: INITIAL_SCAN_STRIDE,
        }
    }
}

impl TextIndex {
    fn line_point(&self, encoding: &str, line: u64) -> Option<(u64, u64)> {
        self.line_points
            .iter()
            .filter(|point| point.encoding == encoding && point.line <= line)
            .max_by_key(|point| point.line)
            .map(|point| (point.offset, point.line))
    }

    fn scan_point(&self, encoding: &str, offset: u64) -> Option<(u64, u64)> {
        self.line_points
            .iter()
            .filter(|point| point.encoding == encoding && point.offset <= offset)
            .map(|point| (point.offset, point.line))
            .chain(
                self.scan_points
                    .iter()
                    .filter(|point| point.encoding == encoding && point.offset <= offset)
                    .map(|point| (point.offset, point.line)),
            )
            .max_by_key(|point| point.0)
    }

    fn offset_point_before(&self, encoding: &str, offset: u64) -> Option<(u64, u64)> {
        self.line_points
            .iter()
            .filter(|point| point.encoding == encoding && point.offset < offset)
            .map(|point| (point.offset, point.line))
            .chain(
                self.page_points
                    .iter()
                    .filter(|point| point.encoding == encoding && point.start < offset)
                    .map(|point| (point.start, point.line)),
            )
            .chain(
                self.scan_points
                    .iter()
                    .filter(|point| point.encoding == encoding && point.offset < offset)
                    .map(|point| (point.offset, point.line)),
            )
            .max_by_key(|point| point.0)
    }

    fn before_point(
        &self,
        encoding: &str,
        offset: u64,
        rows: usize,
        wrap: usize,
    ) -> Option<(u64, u64)> {
        self.page_points
            .iter()
            .rev()
            .find(|point| {
                point.encoding == encoding
                    && point.next == offset
                    && point.rows == rows
                    && point.wrap == wrap
            })
            .map(|point| (point.start, point.line))
    }

    fn remember_line(&mut self, encoding: &str, line: u64, offset: u64) {
        if line != 1 && (self.line_stride == 0 || !line.is_multiple_of(self.line_stride)) {
            return;
        }
        if let Some(existing) = self
            .line_points
            .iter_mut()
            .find(|point| point.encoding == encoding && point.line == line)
        {
            existing.offset = offset;
            return;
        }
        self.line_points.push(LinePoint {
            encoding: encoding.to_owned(),
            line,
            offset,
        });
        while self.line_points.len() > MAX_LINE_POINTS {
            self.line_stride = self.line_stride.max(128).saturating_mul(2);
            self.line_points
                .retain(|point| point.line == 1 || point.line % self.line_stride == 0);
        }
    }

    fn remember_scan_point(&mut self, encoding: &str, line: u64, offset: u64) {
        if let Some(existing) = self
            .scan_points
            .iter_mut()
            .find(|point| point.encoding == encoding && point.offset == offset)
        {
            existing.line = line;
            return;
        }
        if self
            .scan_points
            .iter()
            .filter(|point| point.encoding == encoding)
            .map(|point| point.offset)
            .max()
            .is_some_and(|last| offset <= last || offset - last < self.scan_stride)
        {
            return;
        }
        self.scan_points.push(LinePoint {
            encoding: encoding.to_owned(),
            line,
            offset,
        });
        while self.scan_points.len() > MAX_SCAN_POINTS {
            self.scan_stride = self.scan_stride.saturating_mul(2);
            self.scan_points.sort_by(|left, right| {
                (&left.encoding, left.offset).cmp(&(&right.encoding, right.offset))
            });
            let mut seen = HashMap::<String, usize>::new();
            self.scan_points.retain(|point| {
                let count = seen.entry(point.encoding.clone()).or_default();
                *count += 1;
                *count % 2 == 1
            });
        }
    }

    fn remember_page(&mut self, point: PagePoint) {
        if let Some(existing) = self.page_points.iter_mut().find(|existing| {
            existing.encoding == point.encoding
                && existing.start == point.start
                && existing.rows == point.rows
                && existing.wrap == point.wrap
        }) {
            *existing = point;
        } else {
            self.page_points.push_back(point);
        }
        while self.page_points.len() > MAX_PAGE_POINTS {
            self.page_points.pop_front();
        }
    }
}

impl Viewer {
    pub fn page(&self, request: &PageRequest, c: &Control) -> Result<Page> {
        let mut index = self
            .text_index
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        self.read_checked(c, |file| {
            c.check()?;
            let size = self.size();
            let codec = choose_codec(file, request.encoding.as_deref(), size, c)?;
            let encoding_name = codec.name();
            let rows = request.rows.clamp(1, MAX_ROWS);
            let wrap = request
                .wrap
                .unwrap_or(MAX_ROW_CHARS)
                .clamp(1, MAX_ROW_CHARS);
            let content_start = codec.bom_len.min(size);
            index.remember_line(&encoding_name, 1, content_start);

            if request.hex {
                return page_hex(
                    file,
                    request,
                    c,
                    &codec,
                    &mut index,
                    PageBounds {
                        rows,
                        size,
                        content_start,
                    },
                );
            }

            let (start, line, hit) = match &request.seek {
                SeekTo::Offset(offset) => {
                    let start = (*offset).clamp(content_start, size);
                    let line = line_number_at(file, &index, &codec, start, content_start, c)?;
                    (start, line, None)
                }
                SeekTo::Line(line) => {
                    let (start, line) =
                        seek_line(file, &mut index, &codec, *line, content_start, size, c)?;
                    (start, line, None)
                }
                SeekTo::Before(offset) => {
                    let target = (*offset).clamp(content_start, size);
                    let point = if let Some(point) =
                        index.before_point(&encoding_name, target, rows, wrap)
                    {
                        point
                    } else {
                        seek_before(
                            file,
                            &mut index,
                            &codec,
                            BeforeRequest {
                                target,
                                rows,
                                wrap,
                                content_start,
                                size,
                            },
                            c,
                        )?
                    };
                    (point.0, point.1, None)
                }
                SeekTo::Find { from, query } => {
                    let start_from = (*from).clamp(content_start, size);
                    let Some(hit) = find_text(
                        file,
                        &codec,
                        &mut index,
                        FindRequest {
                            content_start,
                            from: start_from,
                            size,
                            query,
                        },
                        c,
                    )?
                    else {
                        return Ok(Page {
                            encoding: encoding_name,
                            replacements: false,
                            offset: start_from,
                            next: start_from,
                            lines: Vec::new(),
                            hit: None,
                            plain: String::new(),
                        });
                    };
                    let line = line_number_at(file, &index, &codec, hit, content_start, c)?;
                    (hit, line, Some(hit))
                }
            };

            let rendered = render_text_page(
                file,
                &codec,
                RenderRequest {
                    start,
                    line,
                    rows,
                    wrap,
                    size,
                },
                c,
            )?;
            for point in &rendered.line_points {
                index.remember_line(&encoding_name, point.line, point.offset);
            }
            index.remember_page(PagePoint {
                encoding: encoding_name.clone(),
                start,
                next: rendered.page.next,
                line,
                rows,
                wrap,
            });
            Ok(Page {
                encoding: encoding_name,
                replacements: rendered.page.replacements,
                offset: start,
                next: rendered.page.next,
                lines: rendered.page.lines,
                hit,
                plain: rendered.page.plain,
            })
        })
    }
}

fn choose_codec(
    file: &mut std::fs::File,
    requested: Option<&str>,
    size: u64,
    c: &Control,
) -> Result<Codec> {
    let mut sample = [0u8; READ_BUFFER];
    file.seek(SeekFrom::Start(0))?;
    let sample_limit = size.min(READ_BUFFER as u64) as usize;
    let mut count = 0;
    while count < sample_limit {
        c.check()?;
        let read = file.read(&mut sample[count..sample_limit])?;
        if read == 0 {
            break;
        }
        count += read;
    }
    let sample = &sample[..count];
    let bom = Encoding::for_bom(sample);

    let encoding = if let Some(label) = requested {
        explicit_encoding(label)?
    } else if let Some((encoding, _)) = bom {
        supported_encoding(encoding).ok_or_else(|| Error::option("viewer.encoding"))?
    } else if prefer_utf8(sample, count as u64 == size) {
        UTF_8
    } else {
        c.check()?;
        let mut detector = chardetng::EncodingDetector::new();
        detector.feed(sample, true);
        supported_encoding(detector.guess(None, true)).unwrap_or(UTF_8)
    };
    let bom_len = bom
        .filter(|(bom_encoding, _)| bom_encoding.name() == encoding.name())
        .map_or(0, |(_, length)| length as u64);
    Ok(Codec { encoding, bom_len })
}

fn explicit_encoding(label: &str) -> Result<&'static Encoding> {
    match label.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "utf8" | "utf-8" => Ok(UTF_8),
        "utf16le" | "utf-16le" => Ok(UTF_16LE),
        "utf16be" | "utf-16be" => Ok(UTF_16BE),
        "gbk" | "cp936" | "windows-936" => Ok(GBK),
        "gb18030" | "gb-18030" => Ok(GB18030),
        "cp932" | "shift-jis" | "shift_jis" | "sjis" => Ok(SHIFT_JIS),
        "big5" | "big-5" | "cn-big5" => Ok(BIG5),
        "windows-1252" | "cp1252" => Ok(WINDOWS_1252),
        _ => Err(Error::option("viewer.encoding")),
    }
}

fn prefer_utf8(sample: &[u8], complete: bool) -> bool {
    let Err(error) = std::str::from_utf8(sample) else {
        return true;
    };
    let valid_up_to = error.valid_up_to();
    let tail = sample.len().saturating_sub(valid_up_to);
    tail <= 4
        && (complete || error.error_len().is_none())
        && sample[..valid_up_to].iter().any(|byte| *byte >= 0x80)
        && std::str::from_utf8(&sample[..valid_up_to]).is_ok()
}

fn supported_encoding(encoding: &'static Encoding) -> Option<&'static Encoding> {
    [
        UTF_8,
        UTF_16LE,
        UTF_16BE,
        GBK,
        GB18030,
        SHIFT_JIS,
        BIG5,
        WINDOWS_1252,
    ]
    .into_iter()
    .find(|candidate| candidate.name() == encoding.name())
}

fn page_hex(
    file: &mut std::fs::File,
    request: &PageRequest,
    c: &Control,
    codec: &Codec,
    index: &mut TextIndex,
    bounds: PageBounds,
) -> Result<Page> {
    let PageBounds {
        rows,
        size,
        content_start,
    } = bounds;
    let (start, hard_end, hit) = match &request.seek {
        SeekTo::Offset(offset) => ((*offset).clamp(0, size), size, None),
        SeekTo::Line(line) => (
            line.saturating_sub(1).saturating_mul(16).min(size),
            size,
            None,
        ),
        SeekTo::Before(offset) => {
            let end = (*offset).clamp(0, size);
            let span = (rows as u64).saturating_mul(16);
            (end.saturating_sub(span), end, None)
        }
        SeekTo::Find { from, query } => {
            let from = (*from).clamp(content_start, size);
            let Some(hit) = find_text(
                file,
                codec,
                index,
                FindRequest {
                    content_start,
                    from,
                    size,
                    query,
                },
                c,
            )?
            else {
                return Ok(Page {
                    encoding: codec.name(),
                    replacements: false,
                    offset: from,
                    next: from,
                    lines: Vec::new(),
                    hit: None,
                    plain: String::new(),
                });
            };
            (hit, size, Some(hit))
        }
    };
    file.seek(SeekFrom::Start(start))?;
    let max_bytes = rows.saturating_mul(16);
    let read_limit = hard_end
        .min(size)
        .min(start.saturating_add(max_bytes as u64));
    let mut bytes = Vec::with_capacity((read_limit - start) as usize);
    let mut buffer = [0u8; 16 * 1024];
    while start + (bytes.len() as u64) < read_limit {
        c.check()?;
        let remaining = (read_limit - start - bytes.len() as u64).min(buffer.len() as u64) as usize;
        let count = file.read(&mut buffer[..remaining])?;
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
    let mut lines = Vec::with_capacity(rows);
    let mut plain = String::new();
    for (row, chunk) in bytes.chunks(16).enumerate() {
        let offset = start + (row * 16) as u64;
        let hex = chunk
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect::<Vec<_>>()
            .join(" ");
        let mut padded = hex.clone();
        if chunk.len() < 16 {
            padded.push_str(&"   ".repeat(16 - chunk.len()));
        } else {
            padded.push_str("  ");
        }
        let ascii = chunk
            .iter()
            .map(|byte| {
                if (0x20..=0x7e).contains(byte) {
                    char::from(*byte)
                } else {
                    '.'
                }
            })
            .collect::<String>();
        lines.push(format!("{offset:016X}  {padded} |{ascii}|"));
        if !plain.is_empty() {
            plain.push('\n');
        }
        plain.push_str(&hex);
    }
    Ok(Page {
        encoding: codec.name(),
        replacements: false,
        offset: start,
        next: start + bytes.len() as u64,
        lines,
        hit,
        plain,
    })
}

/// Map every scalar, including rare two-scalar Big5 mappings, back to
/// the byte offset of its encoded unit. Units occupy at most four bytes.
fn decode_unit<'a>(
    encoding: &'static Encoding,
    bytes: &'a [u8],
    scratch: &'a mut [u8; 16],
) -> &'a str {
    if (encoding == UTF_8 || bytes.is_ascii() && encoding != UTF_16LE && encoding != UTF_16BE)
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        return text;
    }
    let mut decoder = encoding.new_decoder_without_bom_handling();
    let (_, read, written, _) = decoder.decode_to_utf8(bytes, scratch, true);
    debug_assert_eq!(read, bytes.len());
    std::str::from_utf8(&scratch[..written]).expect("encoding_rs produced UTF-8")
}

fn find_text(
    file: &mut std::fs::File,
    codec: &Codec,
    index: &mut TextIndex,
    request: FindRequest<'_>,
    c: &Control,
) -> Result<Option<u64>> {
    let FindRequest {
        content_start,
        from,
        size,
        query,
    } = request;
    if query.is_empty() {
        return Err(Error::option("viewer.find_empty"));
    }
    if query.len() > 4 * MAX_FIND_BYTES {
        return Err(Error::option("viewer.find_limit"));
    }
    let (encoded_query, _, had_errors) = codec.encoding.encode(query);
    if had_errors {
        return Err(Error::option("viewer.find_encoding"));
    }
    let encoded_length = if matches!(codec.encoding.name(), "UTF-16LE" | "UTF-16BE") {
        query.encode_utf16().count().saturating_mul(2)
    } else {
        encoded_query.len()
    };
    if encoded_length > MAX_FIND_BYTES {
        return Err(Error::option("viewer.find_limit"));
    }
    let needle = query.chars().collect::<Vec<_>>();
    let mut prefix = vec![0usize; needle.len()];
    let mut matched = 0usize;
    for index in 1..needle.len() {
        while matched > 0 && needle[index] != needle[matched] {
            matched = prefix[matched - 1];
        }
        if needle[index] == needle[matched] {
            matched += 1;
        }
        prefix[index] = matched;
    }
    let encoding_name = codec.name();
    let (start, mut line) = index
        .scan_point(&encoding_name, from)
        .unwrap_or((content_start, 1));
    let mut stream = ByteStream::new(file, start, size, c)?;
    let mut offsets = VecDeque::with_capacity(needle.len());
    let mut next_scan = start.saturating_add(index.scan_stride);
    let mut previous_was_cr = false;
    // Every buffer refill checks cancellation. Do not take the task mutex
    // on every character, especially for a long single-line file.
    while let Some((length, newline)) = stream.peek_unit(codec.encoding)? {
        let unit_offset = stream.position();
        let unit = stream.current_unit(length);
        let mut scratch = [0; 16];
        let chars = decode_unit(codec.encoding, unit, &mut scratch);
        for character in chars.chars() {
            while matched > 0 && character != needle[matched] {
                matched = prefix[matched - 1];
            }
            if character == needle[matched] {
                matched += 1;
            }
            offsets.push_back(unit_offset);
            if offsets.len() > needle.len() {
                offsets.pop_front();
            }
            if matched == needle.len() {
                if let Some(&hit) = offsets.front()
                    && hit >= from
                {
                    return Ok(Some(hit));
                }
                matched = prefix[matched - 1];
            }
        }
        stream.consume(length);
        match newline {
            Some(Newline::CarriageReturn) => {
                line = line.saturating_add(1);
                previous_was_cr = true;
            }
            Some(Newline::LineFeed) => {
                if !previous_was_cr {
                    line = line.saturating_add(1);
                }
                previous_was_cr = false;
            }
            None => previous_was_cr = false,
        }
        let position = stream.position();
        if position >= next_scan && !previous_was_cr {
            c.update(|progress| progress.done = position)?;
            index.remember_scan_point(&encoding_name, line, position);
            next_scan = position.saturating_add(index.scan_stride);
        }
    }
    Ok(None)
}

struct RenderedPage {
    page: Page,
    line_points: Vec<LinePoint>,
}

struct RawRow {
    start: u64,
    next: u64,
    line: u64,
    next_line: u64,
    text: Vec<u8>,
    newline: Vec<Newline>,
}

#[derive(Clone, Copy)]
enum Newline {
    CarriageReturn,
    LineFeed,
}

fn render_text_page(
    file: &mut std::fs::File,
    codec: &Codec,
    request: RenderRequest,
    c: &Control,
) -> Result<RenderedPage> {
    let RenderRequest {
        start,
        line,
        rows,
        wrap,
        size,
    } = request;
    let mut stream = ByteStream::new(file, start, size, c)?;
    let mut lines = Vec::with_capacity(rows);
    let mut plain = String::new();
    let mut replacements = false;
    let mut next_line = line;
    let mut line_points = Vec::new();
    while lines.len() < rows {
        c.check()?;
        let Some(row) = read_row(&mut stream, codec.encoding, next_line, wrap)? else {
            break;
        };
        let (decoded, errors) = codec.encoding.decode_without_bom_handling(&row.text);
        replacements |= errors;
        let decoded = safe_text(&decoded);
        lines.push(format!("{:>8} | {}", row.line, decoded));
        plain.push_str(&decoded);
        for newline in &row.newline {
            match newline {
                Newline::CarriageReturn => plain.push('\r'),
                Newline::LineFeed => plain.push('\n'),
            }
        }
        next_line = row.next_line;
        if row.next_line != row.line {
            line_points.push(LinePoint {
                encoding: codec.name(),
                line: row.next_line,
                offset: row.next,
            });
        }
    }
    let next = stream.position();
    Ok(RenderedPage {
        page: Page {
            encoding: codec.name(),
            replacements,
            offset: start,
            next,
            lines,
            hit: None,
            plain,
        },
        line_points,
    })
}

fn read_row(
    stream: &mut ByteStream<'_>,
    encoding: &'static Encoding,
    line: u64,
    wrap: usize,
) -> Result<Option<RawRow>> {
    let start = stream.position();
    let mut text = Vec::new();
    let mut newline = Vec::new();
    let mut chars = 0usize;
    while let Some((length, kind)) = stream.peek_unit(encoding)? {
        if let Some(kind) = kind {
            stream.consume(length);
            newline.push(kind);
            if matches!(kind, Newline::CarriageReturn)
                && let Some((next_length, Some(Newline::LineFeed))) = stream.peek_unit(encoding)?
            {
                stream.consume(next_length);
                newline.push(Newline::LineFeed);
            }
            break;
        }
        if chars == wrap {
            break;
        }
        stream.consume_into(length, &mut text);
        chars += 1;
    }
    if text.is_empty() && newline.is_empty() {
        return Ok(None);
    }
    let next = stream.position();
    Ok(Some(RawRow {
        start,
        next,
        line,
        next_line: if newline.is_empty() {
            line
        } else {
            line.saturating_add(1)
        },
        text,
        newline,
    }))
}

struct ByteStream<'a> {
    file: &'a mut std::fs::File,
    buffer: Vec<u8>,
    cursor: usize,
    base: u64,
    limit: u64,
    eof: bool,
    control: &'a Control,
}

impl<'a> ByteStream<'a> {
    fn new(
        file: &'a mut std::fs::File,
        start: u64,
        limit: u64,
        control: &'a Control,
    ) -> Result<Self> {
        file.seek(SeekFrom::Start(start))?;
        Ok(Self {
            file,
            buffer: Vec::with_capacity(READ_BUFFER + 4),
            cursor: 0,
            base: start,
            limit,
            eof: false,
            control,
        })
    }

    fn position(&self) -> u64 {
        self.base + self.cursor as u64
    }

    fn available(&self) -> usize {
        self.buffer.len() - self.cursor
    }

    fn current_unit(&self, length: usize) -> &[u8] {
        let end = (self.cursor + length).min(self.buffer.len());
        &self.buffer[self.cursor..end]
    }

    fn ensure(&mut self, needed: usize) -> Result<()> {
        while self.available() < needed && !self.eof {
            self.control.check()?;
            if self.cursor != 0 {
                self.buffer.drain(..self.cursor);
                self.base += self.cursor as u64;
                self.cursor = 0;
            }
            let remaining_limit = self
                .limit
                .saturating_sub(self.position() + self.available() as u64);
            if remaining_limit == 0 {
                self.eof = true;
                break;
            }
            let mut chunk = [0u8; READ_BUFFER];
            let capacity = remaining_limit.min(chunk.len() as u64) as usize;
            let count = self.file.read(&mut chunk[..capacity])?;
            if count == 0 {
                self.eof = true;
                break;
            }
            self.buffer.extend_from_slice(&chunk[..count]);
        }
        Ok(())
    }

    fn peek_unit(
        &mut self,
        encoding: &'static Encoding,
    ) -> Result<Option<(usize, Option<Newline>)>> {
        self.ensure(1)?;
        if self.available() == 0 {
            return Ok(None);
        }
        let first = self.buffer[self.cursor];
        let name = encoding.name();
        if name == "UTF-16LE" || name == "UTF-16BE" {
            self.ensure(2)?;
            let available = self.available();
            if available < 2 {
                return Ok(Some((1, None)));
            }
            let second = self.buffer[self.cursor + 1];
            let unit = if name == "UTF-16LE" {
                u16::from_le_bytes([first, second])
            } else {
                u16::from_be_bytes([first, second])
            };
            let newline = match unit {
                0x000d => Some(Newline::CarriageReturn),
                0x000a => Some(Newline::LineFeed),
                _ => None,
            };
            if (0xd800..=0xdbff).contains(&unit) {
                self.ensure(4)?;
                if self.available() >= 4 {
                    let third = self.buffer[self.cursor + 2];
                    let fourth = self.buffer[self.cursor + 3];
                    let low = if name == "UTF-16LE" {
                        u16::from_le_bytes([third, fourth])
                    } else {
                        u16::from_be_bytes([third, fourth])
                    };
                    if (0xdc00..=0xdfff).contains(&low) {
                        return Ok(Some((4, newline)));
                    }
                }
            }
            return Ok(Some((2, newline)));
        }
        if first == b'\r' {
            return Ok(Some((1, Some(Newline::CarriageReturn))));
        }
        if first == b'\n' {
            return Ok(Some((1, Some(Newline::LineFeed))));
        }
        if name == "GB18030" && (0x81..=0xfe).contains(&first) {
            self.ensure(2)?;
            if self.available() < 2 {
                return Ok(Some((1, None)));
            }
            let second = self.buffer[self.cursor + 1];
            if (0x30..=0x39).contains(&second) {
                self.ensure(4)?;
                if self.available() >= 4
                    && (0x81..=0xfe).contains(&self.buffer[self.cursor + 2])
                    && (0x30..=0x39).contains(&self.buffer[self.cursor + 3])
                {
                    return Ok(Some((4, None)));
                }
                return Ok(Some((1, None)));
            }
            if (0x40..=0xfe).contains(&second) && second != 0x7f {
                return Ok(Some((2, None)));
            }
            return Ok(Some((1, None)));
        }
        let expected = if name == "UTF-8" {
            match first {
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => 1,
            }
        } else if name == "GBK" || name == "Big5" {
            if (0x81..=0xfe).contains(&first) { 2 } else { 1 }
        } else if name == "Shift_JIS" {
            if (0x81..=0x9f).contains(&first) || (0xe0..=0xfc).contains(&first) {
                2
            } else {
                1
            }
        } else {
            1
        };
        if expected == 1 {
            return Ok(Some((1, None)));
        }
        self.ensure(expected)?;
        if self.available() < expected {
            return Ok(Some((1, None)));
        }
        let second = self.buffer[self.cursor + 1];
        let valid_trail = if name == "UTF-8" {
            (0x80..=0xbf).contains(&second)
        } else if name == "GBK" {
            (0x40..=0xfe).contains(&second) && second != 0x7f
        } else if name == "Big5" {
            (0x40..=0x7e).contains(&second) || (0xa1..=0xfe).contains(&second)
        } else {
            (0x40..=0x7e).contains(&second) || (0x80..=0xfc).contains(&second)
        };
        if !valid_trail {
            return Ok(Some((1, None)));
        }
        if name == "UTF-8" && expected >= 3 {
            let third = self.buffer[self.cursor + 2];
            if !(0x80..=0xbf).contains(&third) {
                return Ok(Some((1, None)));
            }
        }
        if name == "UTF-8" && expected == 4 {
            let fourth = self.buffer[self.cursor + 3];
            if !(0x80..=0xbf).contains(&fourth) {
                return Ok(Some((1, None)));
            }
        }
        Ok(Some((expected, None)))
    }

    fn consume(&mut self, length: usize) {
        let end = (self.cursor + length).min(self.buffer.len());
        self.cursor = end;
    }

    fn consume_into(&mut self, length: usize, output: &mut Vec<u8>) {
        let end = (self.cursor + length).min(self.buffer.len());
        output.extend_from_slice(&self.buffer[self.cursor..end]);
        self.cursor = end;
    }
}

fn line_number_at(
    file: &mut std::fs::File,
    index: &TextIndex,
    codec: &Codec,
    offset: u64,
    content_start: u64,
    c: &Control,
) -> Result<u64> {
    let encoding = codec.name();
    let (start, line) = index
        .scan_point(&encoding, offset)
        .unwrap_or((content_start, 1));
    let mut stream = ByteStream::new(file, start, offset, c)?;
    let mut line = line;
    while let Some((length, kind)) = stream.peek_unit(codec.encoding)? {
        if let Some(kind) = kind {
            stream.consume(length);
            line = line.saturating_add(1);
            if matches!(kind, Newline::CarriageReturn)
                && let Some((next_length, Some(Newline::LineFeed))) =
                    stream.peek_unit(codec.encoding)?
            {
                stream.consume(next_length);
            }
        } else {
            stream.consume(length);
        }
    }
    Ok(line)
}

fn seek_line(
    file: &mut std::fs::File,
    index: &mut TextIndex,
    codec: &Codec,
    requested_line: u64,
    content_start: u64,
    size: u64,
    c: &Control,
) -> Result<(u64, u64)> {
    let requested_line = requested_line.max(1);
    let encoding = codec.name();
    let (start, mut line) = index
        .line_point(&encoding, requested_line)
        .unwrap_or((content_start, 1));
    let mut stream = ByteStream::new(file, start, size, c)?;
    let mut line_start = start;
    index.remember_line(&encoding, line, line_start);
    while line < requested_line {
        let Some((length, kind)) = stream.peek_unit(codec.encoding)? else {
            return Ok((size, requested_line));
        };
        if let Some(kind) = kind {
            stream.consume(length);
            if matches!(kind, Newline::CarriageReturn)
                && let Some((next_length, Some(Newline::LineFeed))) =
                    stream.peek_unit(codec.encoding)?
            {
                stream.consume(next_length);
            }
            line = line.saturating_add(1);
            line_start = stream.position();
            index.remember_line(&encoding, line, line_start);
        } else {
            stream.consume(length);
        }
    }
    Ok((line_start.min(size), line))
}

fn seek_before(
    file: &mut std::fs::File,
    index: &mut TextIndex,
    codec: &Codec,
    request: BeforeRequest,
    c: &Control,
) -> Result<(u64, u64)> {
    let BeforeRequest {
        target,
        rows,
        wrap,
        content_start,
        size,
    } = request;
    let encoding = codec.name();
    let (start, line) = index
        .offset_point_before(&encoding, target)
        .unwrap_or((content_start, 1));
    let mut stream = ByteStream::new(file, start, target, c)?;
    let mut recent = VecDeque::with_capacity(rows);
    let mut line_number = line;
    while let Some(row) = read_row(&mut stream, codec.encoding, line_number, wrap)? {
        if recent.len() == rows {
            recent.pop_front();
        }
        recent.push_back((row.start, row.line));
        line_number = row.next_line;
        if row.next >= target {
            break;
        }
    }
    if let Some(point) = recent.front().copied() {
        return Ok(point);
    }
    if target <= start {
        return Ok((start, line));
    }
    let fallback = target.min(size);
    Ok((fallback, line_number))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewer::Viewer;
    use std::{fs, path::Path};

    fn open_bytes(bytes: &[u8]) -> (tempfile::TempDir, Viewer) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sample.txt");
        fs::write(&path, bytes).unwrap();
        let viewer = Viewer::disk(Path::new(&path), &Control::default()).unwrap();
        (directory, viewer)
    }

    #[test]
    fn pages_preserve_source_newlines_and_byte_offsets() {
        let (_directory, viewer) = open_bytes("甲\n乙\r\n丙".as_bytes());
        let first = viewer
            .page(
                &PageRequest {
                    rows: 1,
                    ..PageRequest::default()
                },
                &Control::default(),
            )
            .unwrap();
        assert_eq!(first.offset, 0);
        assert_eq!(first.next, "甲\n".len() as u64);
        assert_eq!(first.plain, "甲\n");
        let second = viewer
            .page(
                &PageRequest {
                    seek: SeekTo::Offset(first.next),
                    rows: 1,
                    ..PageRequest::default()
                },
                &Control::default(),
            )
            .unwrap();
        assert_eq!(second.plain, "乙\r\n");
        assert_eq!(second.next, "甲\n乙\r\n".len() as u64);
        assert!(second.lines[0].contains("乙"));
    }

    #[test]
    fn line_seek_and_before_use_exact_offsets() {
        let (_directory, viewer) = open_bytes(b"one\ntwo\nthree\nfour");
        let third = viewer
            .page(
                &PageRequest {
                    seek: SeekTo::Line(3),
                    rows: 1,
                    ..PageRequest::default()
                },
                &Control::default(),
            )
            .unwrap();
        assert_eq!(third.offset, 8);
        assert_eq!(third.plain, "three\n");
        let previous = viewer
            .page(
                &PageRequest {
                    seek: SeekTo::Before(third.offset),
                    rows: 1,
                    ..PageRequest::default()
                },
                &Control::default(),
            )
            .unwrap();
        assert_eq!(previous.offset, 4);
        assert_eq!(previous.plain, "two\n");
    }

    #[test]
    fn find_matches_across_read_blocks() {
        let mut bytes = vec![b'a'; READ_BUFFER - 2];
        bytes.extend_from_slice("跨块查找".as_bytes());
        bytes.extend(vec![b'b'; READ_BUFFER]);
        let (_directory, viewer) = open_bytes(&bytes);
        let page = viewer
            .page(
                &PageRequest {
                    seek: SeekTo::Find {
                        from: 0,
                        query: "跨块查找".into(),
                    },
                    rows: 1,
                    wrap: Some(16),
                    ..PageRequest::default()
                },
                &Control::default(),
            )
            .unwrap();
        assert_eq!(page.hit, Some((READ_BUFFER - 2) as u64));
        assert!(page.plain.starts_with("跨块查找"));
    }

    #[test]
    fn find_decodes_utf16le_and_utf16be_and_keeps_byte_offsets() {
        for (encoding, little_endian) in [("utf-16le", true), ("utf-16be", false)] {
            let mut bytes = utf16_bytes("前", little_endian);
            let expected_offset = bytes.len() as u64;
            bytes.extend_from_slice(&utf16_bytes("雪后", little_endian));
            let (_directory, viewer) = open_bytes(&bytes);
            let page = viewer
                .page(
                    &PageRequest {
                        encoding: Some(encoding.into()),
                        seek: SeekTo::Find {
                            from: 0,
                            query: "雪".into(),
                        },
                        rows: 1,
                        ..PageRequest::default()
                    },
                    &Control::default(),
                )
                .unwrap();
            assert_eq!(page.hit, Some(expected_offset), "{encoding}");
            assert_eq!(page.plain, "雪后", "{encoding}");
        }
    }

    #[test]
    fn find_does_not_match_utf16_bytes_at_odd_offsets() {
        for encoding in ["utf-16le", "utf-16be"] {
            let (_directory, viewer) = open_bytes(&[0x00, b'A']);
            let page = viewer
                .page(
                    &PageRequest {
                        encoding: Some(encoding.into()),
                        seek: SeekTo::Find {
                            from: 1,
                            query: "A".into(),
                        },
                        ..PageRequest::default()
                    },
                    &Control::default(),
                )
                .unwrap();
            assert_eq!(page.hit, None, "{encoding}");
        }
    }

    #[test]
    fn find_does_not_match_legacy_multibyte_trail_bytes() {
        for (encoding, character, query) in [("gbk", "ˊ", "@"), ("cp932", "¨", "N")] {
            let codec = explicit_encoding(encoding).unwrap();
            let (encoded, _, errors) = codec.encode(character);
            assert!(!errors, "{encoding}");
            assert_eq!(encoded.len(), 2, "{encoding}");
            assert_eq!(encoded[1], query.as_bytes()[0], "{encoding}");

            let mut bytes = vec![b'z'];
            bytes.extend_from_slice(encoded.as_ref());
            let (_directory, viewer) = open_bytes(&bytes);
            let page = viewer
                .page(
                    &PageRequest {
                        encoding: Some(encoding.into()),
                        seek: SeekTo::Find {
                            from: 0,
                            query: query.into(),
                        },
                        ..PageRequest::default()
                    },
                    &Control::default(),
                )
                .unwrap();
            assert_eq!(page.hit, None, "{encoding}");
            let page = viewer
                .page(
                    &PageRequest {
                        encoding: Some(encoding.into()),
                        seek: SeekTo::Find {
                            from: 0,
                            query: character.into(),
                        },
                        ..PageRequest::default()
                    },
                    &Control::default(),
                )
                .unwrap();
            assert_eq!(page.hit, Some(1), "{encoding}");
        }
    }

    #[test]
    fn malformed_utf8_stays_readable_and_reports_replacements() {
        let (_directory, viewer) = {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("bad.txt");
            fs::write(&path, ["中文句子".as_bytes(), &[0xff]].concat()).unwrap();
            let viewer = Viewer::disk(&path, &Control::default()).unwrap();
            (directory, viewer)
        };
        let page = viewer
            .page(
                &PageRequest {
                    ..PageRequest::default()
                },
                &Control::default(),
            )
            .unwrap();
        assert!(page.replacements);
        assert!(page.plain.starts_with("中文句子"));
        assert!(page.plain.contains('�'));
    }

    fn utf16_bytes(text: &str, little_endian: bool) -> Vec<u8> {
        text.encode_utf16()
            .flat_map(|unit| {
                if little_endian {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                }
            })
            .collect()
    }

    #[test]
    fn explicit_gb18030_and_windows_1252_decode() {
        let chinese = "中文𠮷";
        let (gb18030, _, errors) = GB18030.encode(chinese);
        assert!(!errors);
        let (_directory, viewer) = open_bytes(gb18030.as_ref());
        let page = viewer
            .page(
                &PageRequest {
                    encoding: Some("gb-18030".into()),
                    ..PageRequest::default()
                },
                &Control::default(),
            )
            .unwrap();
        assert_eq!(page.plain, chinese);

        let western = "café €";
        let (windows_1252, _, errors) = WINDOWS_1252.encode(western);
        assert!(!errors);
        let (_directory, viewer) = open_bytes(windows_1252.as_ref());
        let page = viewer
            .page(
                &PageRequest {
                    encoding: Some("cp1252".into()),
                    ..PageRequest::default()
                },
                &Control::default(),
            )
            .unwrap();
        assert_eq!(page.plain, western);
    }

    #[test]
    fn very_long_lines_are_split_without_losing_bytes() {
        let contents = "x".repeat(MAX_ROW_CHARS * 3 + 17);
        let (_directory, viewer) = open_bytes(contents.as_bytes());
        let request = PageRequest {
            rows: 1,
            ..PageRequest::default()
        };
        let first = viewer.page(&request, &Control::default()).unwrap();
        let second = viewer
            .page(
                &PageRequest {
                    seek: SeekTo::Offset(first.next),
                    ..request.clone()
                },
                &Control::default(),
            )
            .unwrap();
        let third = viewer
            .page(
                &PageRequest {
                    seek: SeekTo::Offset(second.next),
                    ..request.clone()
                },
                &Control::default(),
            )
            .unwrap();
        let fourth = viewer
            .page(
                &PageRequest {
                    seek: SeekTo::Offset(third.next),
                    ..request
                },
                &Control::default(),
            )
            .unwrap();
        assert_eq!(first.plain.len(), MAX_ROW_CHARS);
        assert_eq!(second.plain.len(), MAX_ROW_CHARS);
        assert_eq!(third.plain.len(), MAX_ROW_CHARS);
        assert_eq!(fourth.plain.len(), 17);
        assert_eq!(first.next, MAX_ROW_CHARS as u64);
        assert_eq!(
            first.plain + &second.plain + &third.plain + &fourth.plain,
            contents
        );
    }

    #[test]
    fn hex_pages_show_sixteen_bytes_and_actual_offsets() {
        let bytes = (0..19).map(|value| value as u8).collect::<Vec<_>>();
        let (_directory, viewer) = open_bytes(&bytes);
        let first = viewer
            .page(
                &PageRequest {
                    hex: true,
                    rows: 1,
                    ..PageRequest::default()
                },
                &Control::default(),
            )
            .unwrap();
        let second = viewer
            .page(
                &PageRequest {
                    hex: true,
                    seek: SeekTo::Offset(first.next),
                    rows: 1,
                    ..PageRequest::default()
                },
                &Control::default(),
            )
            .unwrap();
        assert_eq!(first.next, 16);
        assert_eq!(second.offset, 16);
        assert_eq!(second.next, 19);
        assert_eq!(second.plain, "10 11 12");
    }

    #[test]
    fn exact_wrap_consumes_crlf_without_an_extra_blank_row() {
        let (_directory, viewer) = open_bytes(b"abcd\r\nefgh\nij");
        let c = Control::default();
        let page = viewer
            .page(
                &PageRequest {
                    wrap: Some(4),
                    rows: 2,
                    ..Default::default()
                },
                &c,
            )
            .unwrap();
        assert_eq!(page.plain, "abcd\r\nefgh\n");
        assert_eq!(page.next, 11);
        assert!(page.lines[1].ends_with("2 | efgh"));
    }

    #[test]
    fn lookahead_does_not_read_beyond_the_target_offset() {
        let mut file = tempfile::tempfile().unwrap();
        use std::io::Write;
        file.write_all(b"a\xc3\xa9x").unwrap();
        let c = Control::default();
        let mut stream = ByteStream::new(&mut file, 0, 2, &c).unwrap();
        stream.ensure(2).unwrap();
        stream.consume(1);
        stream.ensure(2).unwrap();
        assert_eq!(stream.available(), 1);
        assert_eq!(file.stream_position().unwrap(), 2);
    }

    #[test]
    fn page_observes_cancellation() {
        let (_directory, viewer) = open_bytes(b"cancel me");
        let control = Control::default();
        control.cancel();
        let error = viewer.page(&PageRequest::default(), &control).unwrap_err();
        assert_eq!(error.code, crate::Code::Cancelled);
    }
}
