use super::*;
use std::fmt::Write;

/// The transport rejects overflow instead of delivering a prefix. Bound the
/// byte count on the platform before allocation as well as here.
pub const MAX_BYTES: usize = 8 * 1024 * 1024;

pub fn write_uris(paths: &[PathBuf]) -> Result<String> {
    if paths.is_empty() || paths.len() > MAX_FILES {
        return Err(limit());
    }
    let mut out = String::new();
    for path in paths {
        let s = path.to_str().ok_or_else(invalid)?;
        if !s.starts_with('/') || s.contains('\0') || s.starts_with("//") {
            return Err(invalid());
        }
        out.push_str("file://");
        for ch in s.bytes() {
            if ch.is_ascii_alphanumeric() || b"/-_.~".contains(&ch) {
                out.push(ch as char);
            } else {
                let _ = write!(&mut out, "%{ch:02X}");
            }
        }
        out.push_str("\r\n");
        if out.len() > MAX_BYTES {
            return Err(limit());
        }
    }
    Ok(out)
}

pub fn parse_uris(bytes: &[u8]) -> Result<Vec<PathBuf>> {
    if bytes.len() > MAX_BYTES {
        return Err(limit());
    }
    let mut result = Vec::new();
    let text = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    for line in text.lines() {
        // The KDE and GNOME cut markers are never authority to remove input.
        if line.is_empty()
            || line.starts_with('#')
            || result.is_empty() && matches!(line, "copy" | "cut")
        {
            continue;
        }
        if result.len() == MAX_FILES {
            return Err(limit());
        }
        let (scheme, body) = line.split_once(':').ok_or_else(invalid)?;
        if !scheme.eq_ignore_ascii_case("file") {
            return Err(invalid());
        }
        let path = if let Some(rest) = body.strip_prefix("//") {
            let slash = rest.find('/').ok_or_else(invalid)?;
            let host = &rest[..slash];
            if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
                return Err(invalid());
            }
            &rest[slash..]
        } else {
            body
        };
        if !path.starts_with('/')
            || path.starts_with("//")
            || path.contains(['?', '#'])
            || path.chars().any(char::is_control)
        {
            return Err(invalid());
        }
        let mut raw = Vec::with_capacity(path.len());
        let mut iter = path.bytes();
        while let Some(byte) = iter.next() {
            if byte == b'%' {
                let mut hex = || {
                    iter.next()
                        .and_then(|b| (b as char).to_digit(16))
                        .ok_or_else(invalid)
                };
                let ch = (hex()? * 16 + hex()?) as u8;
                if ch == b'/' || ch == 0 {
                    return Err(invalid());
                }
                raw.push(ch);
            } else {
                raw.push(byte)
            }
        }
        let path = String::from_utf8(raw).map_err(|_| invalid())?;
        if path.split('/').any(|x| x == ".." || x == ".") {
            return Err(invalid());
        }
        result.push(PathBuf::from(path));
    }
    if result.is_empty() {
        return Err(Error::option("transfer.empty"));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uri_list_round_trip_is_copy_only_and_all_or_nothing() {
        let paths = vec![PathBuf::from("/tmp/分组/% # +.txt"), "/tmp/取消".into()];
        let list = write_uris(&paths).unwrap();
        assert!(list.contains("%25%20%23%20%2B.txt\r\n"));
        for prefix in ["", "# comment\r\n", "cut\n", "copy\n"] {
            assert_eq!(
                parse_uris(format!("{prefix}{list}").as_bytes()).unwrap(),
                paths
            );
        }
        assert_eq!(
            parse_uris(b"file://localhost/a%23%2520").unwrap(),
            vec![PathBuf::from("/a#%20")]
        );
        for bad in [
            "smb://host/doc",
            "file://remote/a",
            "file://user@localhost/a",
            "file:xyz",
            "file:////server/s",
            "file:///ok%00oops",
            "file:///a%2Fb",
            "file:///a/../b",
            "file:///a%gg",
            "file:///a#b",
            "file:///a?b",
            "file:///a/%FF",
        ] {
            assert!(parse_uris(format!("{list}{bad}\r\n").as_bytes()).is_err());
        }
        assert!(parse_uris(&vec![b'x'; MAX_BYTES + 1]).is_err());
    }
}
