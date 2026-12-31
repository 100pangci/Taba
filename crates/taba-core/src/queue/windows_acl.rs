//! Bound every field to the bytes used by the DACL before looking at the SID.
//! Only ACCESS_ALLOWED_ACE and ACCESS_DENIED_ACE have the layout we accept.
use std::io;

#[derive(Debug, PartialEq)]
pub(super) struct Entry<'a> {
    pub allow: bool,
    pub flags: u8,
    pub mask: u32,
    pub sid: &'a [u8],
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "invalid directory ACL")
}

pub(super) fn entries(mut bytes: &[u8], count: u32) -> io::Result<Vec<Entry<'_>>> {
    let mut entries = Vec::new();
    for _ in 0..count {
        // ACE_HEADER and ACCESS_MASK are both four bytes, followed by a SID.
        let [kind, flags, lo, hi, a, b, c, d, ..] = *bytes else {
            return Err(invalid());
        };
        let allow = match kind {
            0 => true,
            1 => false,
            _ => return Err(invalid()),
        };
        let size = usize::from(u16::from_le_bytes([lo, hi]));
        let (ace, rest) = bytes.split_at_checked(size).ok_or_else(invalid)?;
        let sid = ace.get(8..).ok_or_else(invalid)?;
        // A revision-1 SID has an eight-byte prefix and at most 15 DWORDs.
        let [1, subauthorities @ 0..=15, ..] = *sid else {
            return Err(invalid());
        };
        if sid.len() != 8 + usize::from(subauthorities) * 4 {
            return Err(invalid());
        }
        entries.push(Entry {
            allow,
            flags,
            mask: u32::from_le_bytes([a, b, c, d]),
            sid,
        });
        bytes = rest;
    }
    if !bytes.is_empty() {
        return Err(invalid());
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALLOW: [u8; 20] = [
        0, 3, 20, 0, 0, 0, 0, 16, 1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0,
    ];

    #[test]
    fn all_entries_must_fit_and_use_the_simple_ace_layout() {
        let mut deny = ALLOW;
        deny[0] = 1;
        let bytes = [deny, ALLOW].concat();
        let found = entries(&bytes, 2).unwrap();
        assert_eq!(found.len(), 2);
        assert!(!found[0].allow);
        assert_eq!(
            found[1],
            Entry {
                allow: true,
                flags: 3,
                mask: 0x1000_0000,
                sid: &ALLOW[8..]
            }
        );
        assert!(entries(&bytes, 1).is_err());
        assert!(entries(&bytes, 3).is_err());
        for boundary in 0..bytes.len() {
            assert!(entries(&bytes[..boundary], 2).is_err());
        }
    }

    #[test]
    fn invalid_ace_cannot_borrow_a_sid_from_the_next_entry() {
        for (index, value) in [
            (0, 5),
            (2, 0),
            (2, 16),
            (2, 24),
            (3, 1),
            (8, 0),
            (9, 2),
            (9, 16),
        ] {
            let mut bad = ALLOW;
            bad[index] = value;
            assert!(entries(&[bad, ALLOW].concat(), 2).is_err());
        }
    }
}
