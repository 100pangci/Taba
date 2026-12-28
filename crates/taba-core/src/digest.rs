//! 统一的 SHA-256 摘要与十六进制编码。
use sha2::{Digest, Sha256};

/// sha2 0.11 起摘要输出是定长字节数组，不再实现 `LowerHex`，这里统一转成小写十六进制。
pub fn hex_lower(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0x0f) as usize] as char);
    }
    out
}

/// 计算 SHA-256 并返回小写十六进制。
pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex_lower(&h.finalize())
}
