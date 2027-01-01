use std::fmt;

pub const MAGIC: &[u8; 8] = b"TABAPTH1";
pub const MAX_ITEMS: usize = 100_000;
pub const MAX_PATH_BYTES: usize = 1024 * 1024;
pub const MAX_TOTAL_BYTES: usize = 16 * 1024 * 1024;
const HEADER_BYTES: usize = 12;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProtocolError {
    Malformed,
    Empty,
    TooManyItems,
    PathTooLong,
    TooLarge,
    InvalidPath,
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Malformed => "malformed path-list protocol",
            Self::Empty => "path list is empty",
            Self::TooManyItems => "path list has too many items",
            Self::PathTooLong => "path exceeds the byte limit",
            Self::TooLarge => "path list exceeds the byte limit",
            Self::InvalidPath => "path is not a valid local absolute Windows path",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for ProtocolError {}

pub fn validate_path(path: &str) -> Result<(), ProtocolError> {
    let bytes = path.as_bytes();
    let root_bytes = if bytes.len() >= 7
        && &bytes[..4] == b"\\\\?\\"
        && bytes[4].is_ascii_alphabetic()
        && bytes[5] == b':'
        && bytes[6] == b'\\'
    {
        7
    } else if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2] == b'\\'
    {
        3
    } else {
        return Err(ProtocolError::InvalidPath);
    };

    if path.len() > MAX_PATH_BYTES {
        return Err(ProtocolError::PathTooLong);
    }
    if path.chars().any(char::is_control) || path.contains('/') {
        return Err(ProtocolError::InvalidPath);
    }

    let body = &path[root_bytes..];
    let mut segments = body.split('\\').peekable();
    while let Some(segment) = segments.next() {
        if segment.is_empty() {
            if segments.peek().is_some() {
                return Err(ProtocolError::InvalidPath);
            }
            continue;
        }
        if segment == "."
            || segment == ".."
            || segment.ends_with(' ')
            || segment.ends_with('.')
            || segment
                .chars()
                .any(|character| matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
        {
            return Err(ProtocolError::InvalidPath);
        }
    }

    Ok(())
}

pub fn path_from_utf16(units: &[u16]) -> Result<String, ProtocolError> {
    let path = String::from_utf16(units).map_err(|_| ProtocolError::InvalidPath)?;
    validate_path(&path)?;
    Ok(path)
}

pub fn encode_paths(paths: &[String]) -> Result<Vec<u8>, ProtocolError> {
    if paths.is_empty() {
        return Err(ProtocolError::Empty);
    }
    if paths.len() > MAX_ITEMS {
        return Err(ProtocolError::TooManyItems);
    }

    let mut total = HEADER_BYTES;
    for path in paths {
        validate_path(path)?;
        total = total
            .checked_add(4)
            .and_then(|size| size.checked_add(path.len()))
            .ok_or(ProtocolError::TooLarge)?;
        if total > MAX_TOTAL_BYTES {
            return Err(ProtocolError::TooLarge);
        }
    }

    let mut encoded = Vec::with_capacity(total);
    encoded.extend_from_slice(MAGIC);
    encoded.extend_from_slice(&(paths.len() as u32).to_le_bytes());
    for path in paths {
        encoded.extend_from_slice(&(path.len() as u32).to_le_bytes());
        encoded.extend_from_slice(path.as_bytes());
    }
    Ok(encoded)
}

pub fn decode_paths(bytes: &[u8]) -> Result<Vec<String>, ProtocolError> {
    if bytes.len() > MAX_TOTAL_BYTES {
        return Err(ProtocolError::TooLarge);
    }
    if bytes.len() < HEADER_BYTES || &bytes[..8] != MAGIC {
        return Err(ProtocolError::Malformed);
    }

    let count = u32::from_le_bytes(
        bytes[8..12]
            .try_into()
            .map_err(|_| ProtocolError::Malformed)?,
    ) as usize;
    if count == 0 {
        return Err(ProtocolError::Empty);
    }
    if count > MAX_ITEMS {
        return Err(ProtocolError::TooManyItems);
    }
    if count > bytes.len().saturating_sub(HEADER_BYTES) / 5 {
        return Err(ProtocolError::Malformed);
    }

    let mut paths = Vec::with_capacity(count);
    let mut offset = HEADER_BYTES;
    for _ in 0..count {
        let length_end = offset.checked_add(4).ok_or(ProtocolError::Malformed)?;
        let length_bytes = bytes
            .get(offset..length_end)
            .ok_or(ProtocolError::Malformed)?;
        let length = u32::from_le_bytes(
            length_bytes
                .try_into()
                .map_err(|_| ProtocolError::Malformed)?,
        ) as usize;
        if length == 0 {
            return Err(ProtocolError::InvalidPath);
        }
        if length > MAX_PATH_BYTES {
            return Err(ProtocolError::PathTooLong);
        }
        let path_end = length_end
            .checked_add(length)
            .ok_or(ProtocolError::Malformed)?;
        let path_bytes = bytes
            .get(length_end..path_end)
            .ok_or(ProtocolError::Malformed)?;
        let path = std::str::from_utf8(path_bytes).map_err(|_| ProtocolError::Malformed)?;
        validate_path(path)?;
        paths.push(path.to_owned());
        offset = path_end;
    }
    if offset != bytes.len() {
        return Err(ProtocolError::Malformed);
    }

    Ok(paths)
}

#[cfg(any(windows, test))]
pub(crate) fn write_encoded_paths(
    mut output: impl std::io::Write,
    encoded: &[u8],
) -> std::io::Result<()> {
    output.write_all(encoded)?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::Cell,
        io::{self, Write},
    };

    struct TestWriter<'a> {
        bytes: Vec<u8>,
        chunk_size: usize,
        fail_after: Option<usize>,
        interrupt_once: bool,
        closed: &'a Cell<bool>,
    }

    impl Write for TestWriter<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if std::mem::take(&mut self.interrupt_once) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let remaining = self
                .fail_after
                .map_or(usize::MAX, |limit| limit.saturating_sub(self.bytes.len()));
            if remaining == 0 {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            let count = bytes.len().min(self.chunk_size).min(remaining);
            self.bytes.extend_from_slice(&bytes[..count]);
            Ok(count)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Drop for TestWriter<'_> {
        fn drop(&mut self) {
            self.closed.set(true);
        }
    }

    fn sample_paths() -> Vec<String> {
        vec![
            r"C:\资料\100%.zip".to_owned(),
            r"\\?\D:\長い名前\压缩包.7z".to_owned(),
        ]
    }

    #[test]
    fn wire_format_round_trips_unicode_and_percent_paths() {
        let paths = sample_paths();
        let encoded = encode_paths(&paths).unwrap();

        assert_eq!(&encoded[..8], b"TABAPTH1");
        assert_eq!(
            u32::from_le_bytes(encoded[8..12].try_into().unwrap()),
            paths.len() as u32
        );
        assert_eq!(decode_paths(&encoded).unwrap(), paths);
    }

    #[test]
    fn long_path_list_is_fully_encoded_and_decoded() {
        let paths = (0..2_048)
            .map(|index| format!(r"C:\长目录\名称-{index:08}.zip"))
            .collect::<Vec<_>>();
        let encoded = encode_paths(&paths).unwrap();

        assert!(encoded.len() > 32_767);
        assert_eq!(decode_paths(&encoded).unwrap(), paths);
    }

    #[test]
    fn writer_retries_short_and_interrupted_writes_until_the_whole_list_arrives() {
        let paths = (0..2_048)
            .map(|index| format!(r"C:\合成目录\名称-{index:08}.zip"))
            .collect::<Vec<_>>();
        let encoded = encode_paths(&paths).unwrap();
        let closed = Cell::new(false);
        let mut writer = TestWriter {
            bytes: Vec::new(),
            chunk_size: 7,
            fail_after: None,
            interrupt_once: true,
            closed: &closed,
        };

        write_encoded_paths(&mut writer, &encoded).unwrap();

        assert!(encoded.len() > 32_767);
        assert_eq!(writer.bytes, encoded);
        assert_eq!(decode_paths(&writer.bytes).unwrap(), paths);
    }

    #[test]
    fn writer_reports_broken_pipe_before_and_during_the_message() {
        let encoded = encode_paths(&sample_paths()).unwrap();
        for fail_after in [0, 17] {
            let closed = Cell::new(false);
            let mut writer = TestWriter {
                bytes: Vec::new(),
                chunk_size: 7,
                fail_after: Some(fail_after),
                interrupt_once: false,
                closed: &closed,
            };

            let error = write_encoded_paths(&mut writer, &encoded).unwrap_err();

            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
            assert_eq!(writer.bytes, encoded[..fail_after]);
            assert_eq!(decode_paths(&writer.bytes), Err(ProtocolError::Malformed));
        }
    }

    #[test]
    fn writer_reports_zero_progress_as_an_error() {
        let encoded = encode_paths(&sample_paths()).unwrap();
        let closed = Cell::new(false);
        let writer = TestWriter {
            bytes: Vec::new(),
            chunk_size: 0,
            fail_after: None,
            interrupt_once: false,
            closed: &closed,
        };

        let error = write_encoded_paths(writer, &encoded).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::WriteZero);
        assert!(closed.get());
    }

    #[test]
    fn writer_closes_the_owned_stream_before_returning_success_or_failure() {
        let encoded = encode_paths(&sample_paths()).unwrap();
        for fail_after in [None, Some(17)] {
            let closed = Cell::new(false);
            let writer = TestWriter {
                bytes: Vec::new(),
                chunk_size: 7,
                fail_after,
                interrupt_once: false,
                closed: &closed,
            };

            let result = write_encoded_paths(writer, &encoded);

            assert_eq!(result.is_ok(), fail_after.is_none());
            assert!(closed.get());
        }
    }

    #[test]
    fn utf16_conversion_rejects_invalid_and_oversized_names() {
        let unicode = r"C:\目录\😀.zip";
        assert_eq!(
            path_from_utf16(&unicode.encode_utf16().collect::<Vec<_>>()).unwrap(),
            unicode
        );
        assert_eq!(
            path_from_utf16(&[b'C' as u16, b':' as u16, b'\\' as u16, 0xD800]),
            Err(ProtocolError::InvalidPath)
        );

        let exact = format!(r"C:\{}", "a".repeat(MAX_PATH_BYTES - 3));
        assert_eq!(validate_path(&exact), Ok(()));
        let oversized = format!("{exact}a");
        assert_eq!(validate_path(&oversized), Err(ProtocolError::PathTooLong));
    }

    #[test]
    fn decoder_rejects_truncation_trailing_data_and_bad_utf8() {
        let encoded = encode_paths(&sample_paths()).unwrap();
        assert_eq!(
            decode_paths(&encoded[..encoded.len() - 1]),
            Err(ProtocolError::Malformed)
        );
        let mut with_trailing_byte = encoded.clone();
        with_trailing_byte.push(0);
        assert_eq!(
            decode_paths(&with_trailing_byte),
            Err(ProtocolError::Malformed)
        );

        let mut invalid_utf8 = b"TABAPTH1\x01\x00\x00\x00\x04\x00\x00\x00".to_vec();
        invalid_utf8.extend_from_slice(b"C:\\\xFF");
        assert_eq!(decode_paths(&invalid_utf8), Err(ProtocolError::Malformed));

        assert_eq!(decode_paths(b""), Err(ProtocolError::Malformed));
        assert_eq!(
            decode_paths(b"TABAPTH1\x00\x00\x00\x00"),
            Err(ProtocolError::Empty)
        );
    }

    #[test]
    fn encoder_and_decoder_enforce_count_and_total_limits() {
        let too_many = vec![r"C:\x".to_owned(); MAX_ITEMS + 1];
        assert_eq!(encode_paths(&too_many), Err(ProtocolError::TooManyItems));

        let repeated = format!(r"C:\{}", "x".repeat(MAX_PATH_BYTES - 3));
        let too_large = vec![repeated; 17];
        assert_eq!(encode_paths(&too_large), Err(ProtocolError::TooLarge));

        let mut invalid_count = b"TABAPTH1".to_vec();
        invalid_count.extend_from_slice(&((MAX_ITEMS as u32) + 1).to_le_bytes());
        assert_eq!(
            decode_paths(&invalid_count),
            Err(ProtocolError::TooManyItems)
        );
    }

    #[test]
    fn validator_rejects_non_local_or_ambiguous_paths() {
        for path in [
            "relative.zip",
            r"C:relative.zip",
            r"\\server\share\file.zip",
            r"\\?\UNC\server\share\file.zip",
            r"\\.\C:\file.zip",
            r"C:\a\..\file.zip",
            r"C:\a\file.zip:stream",
            r"C:\a/file.zip",
            r"C:\a\*.zip",
            "C:\\a\0.zip",
        ] {
            assert_eq!(
                validate_path(path),
                Err(ProtocolError::InvalidPath),
                "{path:?}"
            );
        }
    }
}
