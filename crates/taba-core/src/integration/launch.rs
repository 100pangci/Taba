//! Desktop launch transport. No commands, archive passwords or overwrite grants.
use super::*;
use std::io::Read;

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_PATH: usize = 1024 * 1024;
const MAX_FILES: usize = 100_000;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launch {
    pub action: Action,
    pub paths: Vec<PathBuf>,
    pub new_window: bool,
}

fn invalid() -> Error {
    Error::option("integration.protocol")
}

fn limit() -> Error {
    Error::msg(Code::Limit, "integration.limit")
}

fn count_bytes(total: &mut usize, len: usize) -> Result<()> {
    if len == 0 {
        return Err(invalid());
    }
    if len > MAX_PATH || *total + 4 + len > MAX_BYTES {
        return Err(limit());
    }
    *total += 4 + len;
    Ok(())
}

fn validate_path(path: &Path) -> Result<()> {
    if !path.is_absolute() || path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(invalid());
    }
    Ok(())
}

impl Launch {
    pub fn validate(&self) -> Result<()> {
        if self.paths.len() > MAX_FILES {
            return Err(limit());
        }
        if self.action != Action::Open && self.paths.is_empty() {
            return Err(invalid());
        }
        let mut total = 12;
        for path in &self.paths {
            count_bytes(&mut total, path.as_os_str().len())?;
            validate_path(path)?;
        }
        Ok(())
    }

    /// On the launching process or a background thread, before any tab is changed.
    pub fn verify(&self) -> Result<()> {
        self.validate()?;
        for path in &self.paths {
            let metadata = fs::metadata(path).map_err(|e| Error::io(e, path))?;
            if !metadata.is_file() && !metadata.is_dir() {
                return Err(Error::msg(Code::Unsupported, "integration.unavailable").at(path));
            }
        }
        Ok(())
    }
}

pub fn read_paths(mut input: impl Read) -> Result<Vec<PathBuf>> {
    let mut header = [0_u8; 8];
    input.read_exact(&mut header).map_err(|_| invalid())?;
    if &header != b"TABAPTH1" {
        return Err(invalid());
    }
    fn number(input: &mut impl Read) -> Result<usize> {
        let mut bytes = [0; 4];
        input.read_exact(&mut bytes).map_err(|_| invalid())?;
        Ok(u32::from_le_bytes(bytes) as usize)
    }
    let count = number(&mut input)?;
    if count == 0 {
        return Err(invalid());
    }
    if count > MAX_FILES {
        return Err(limit());
    }
    let mut paths = Vec::with_capacity(count);
    let mut total = 12;
    for _ in 0..count {
        let len = number(&mut input)?;
        count_bytes(&mut total, len)?;
        let mut bytes = vec![0; len];
        input.read_exact(&mut bytes).map_err(|_| invalid())?;
        let path = PathBuf::from(String::from_utf8(bytes).map_err(|_| invalid())?);
        validate_path(&path)?;
        paths.push(path);
    }
    if input.read(&mut [0])? != 0 {
        return Err(invalid());
    }
    Ok(paths)
}

#[cfg(target_os = "linux")]
pub fn nautilus_paths() -> Result<Vec<PathBuf>> {
    let get = |key| std::env::var_os(key).ok_or_else(invalid);
    nautilus(
        get("NAUTILUS_SCRIPT_SELECTED_URIS")?.as_encoded_bytes(),
        get("NAUTILUS_SCRIPT_SELECTED_FILE_PATHS")?.as_encoded_bytes(),
    )
}

#[cfg(target_os = "linux")]
fn nautilus(uris: &[u8], files: &[u8]) -> Result<Vec<PathBuf>> {
    // Nautilus can convert percent escapes in script arguments. Keep URIs as
    // the framing source, including filenames containing an actual newline.
    if !uris.ends_with(b"\n") {
        return Err(invalid());
    }
    let paths = crate::transfer::parse_uris(uris)?;
    if paths.len() != uris.iter().filter(|&&b| b == b'\n').count() {
        return Err(invalid());
    }
    let mut rest = files;
    for path in &paths {
        rest = rest
            .strip_prefix(path.as_os_str().as_encoded_bytes())
            .and_then(|s| s.strip_prefix(b"\n"))
            .ok_or_else(invalid)?;
    }
    if !rest.is_empty() {
        return Err(invalid());
    }
    Ok(paths)
}

#[cfg(test)]
mod tests;
