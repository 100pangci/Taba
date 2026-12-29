//! KWin can bridge a native source straight to the GPUI top level, ignoring
//! XdndProxy. GPUI 0.3 reads only 1024 words and ignores non-files. Its drop
//! is evidence of user intent, never authority to import a filtered prefix.
//! Read the matching property on our own connection, including INCR chunks.
use super::*;

fn direct_uris(raw: &[u8], supplied: &[PathBuf]) -> Result<Vec<PathBuf>> {
    const GPUI_READ: usize = 1024 * 4;
    // Check the full selection, including any remote or malformed suffix.
    let paths = parse_uris(raw)?;
    let matches = if raw.len() <= GPUI_READ {
        paths == supplied
    } else {
        // Ignore only a final URI cut in the middle by GPUI. Every
        // complete line it read must belong to this same transfer.
        let end = raw[..GPUI_READ]
            .iter()
            .rposition(|b| *b == b'\n')
            .ok_or_else(stale)?;
        let head = parse_uris(&raw[..=end])?;
        supplied.starts_with(&head) && supplied.len() <= head.len() + 1
    };
    if !matches {
        return Err(stale());
    }
    Ok(paths)
}

#[derive(Default)]
pub(super) enum Direct {
    #[default]
    Empty,
    Reading {
        data: Vec<u8>,
        started: Instant,
        minimum: usize,
        submit: Option<Vec<PathBuf>>,
    },
    Ready {
        data: Vec<u8>,
        incremental: bool,
    },
    Failed(Error),
}

impl Direct {
    pub(super) fn expired(&self) -> bool {
        matches!(self, Self::Reading { started, .. } if started.elapsed() > TIMEOUT)
    }
    fn pending(&mut self) -> Option<Vec<PathBuf>> {
        match self {
            Self::Reading { submit, .. } => submit.take(),
            _ => None,
        }
    }
    fn begin(&mut self, size: usize) -> Result<()> {
        if !matches!(self, Self::Empty) || size > MAX_BYTES {
            return Err(Error::option("transfer.invalid"));
        }
        *self = Self::Reading {
            data: Vec::new(),
            started: Instant::now(),
            minimum: size,
            submit: None,
        };
        Ok(())
    }
    fn chunk(&mut self, bytes: Vec<u8>) -> Result<Option<Vec<PathBuf>>> {
        if bytes.len() > MAX_BYTES {
            return Err(Error::option("transfer.limit"));
        }
        match self {
            Self::Empty => {
                *self = Self::Ready {
                    data: bytes,
                    incremental: false,
                }
            }
            Self::Reading {
                data,
                submit,
                minimum,
                ..
            } => {
                if bytes.is_empty() {
                    if data.len() < *minimum {
                        return Err(Error::option("transfer.invalid"));
                    }
                    let pending = submit.take();
                    *self = Self::Ready {
                        data: std::mem::take(data),
                        incremental: true,
                    };
                    return Ok(pending);
                }
                if data.len() + bytes.len() > MAX_BYTES {
                    return Err(Error::option("transfer.limit"));
                }
                data.extend(bytes);
            }
            // XdndPosition may trigger an identical conversion twice
            // before SelectionNotify reaches GPUI. Do not mix selections.
            Self::Ready {
                data,
                incremental: false,
            } if *data == bytes => (),
            _ => return Err(Error::option("transfer.invalid")),
        }
        Ok(None)
    }
    fn submit(&mut self, paths: Vec<PathBuf>) -> Option<Result<Vec<PathBuf>>> {
        if let Self::Reading { submit, .. } = self
            && submit.is_none()
        {
            *submit = Some(paths);
            return None;
        }
        Some(match std::mem::take(self) {
            // A client reading the four-byte INCR header sees no URIs.
            Self::Ready {
                data,
                incremental: true,
            } if paths.is_empty() => parse_uris(&data),
            Self::Ready { data, .. } => direct_uris(&data, &paths),
            Self::Failed(err) => Err(err),
            _ => Err(stale()),
        })
    }
}

impl State {
    pub(super) fn direct_data(&mut self) -> XResult<()> {
        if matches!(self.direct, Direct::Failed(_)) {
            return Ok(());
        }
        let a = &self.atoms;
        let prop = self
            .conn
            .get_property(
                matches!(self.direct, Direct::Reading { .. }),
                self.main,
                a.XDND_DATA,
                AtomEnum::ANY,
                0,
                (MAX_BYTES / 4 + 1) as u32,
            )?
            .reply()?;
        if prop.bytes_after != 0 {
            self.direct_error(Error::option("transfer.limit"));
        } else if prop.type_ == a.INCR {
            match minimum_bytes(&prop).and_then(|size| self.direct.begin(size)) {
                Ok(()) => {
                    self.conn.delete_property(self.main, a.XDND_DATA)?;
                }
                Err(error) => self.direct_error(error),
            }
        } else if prop.type_ != a.Uri || prop.format != 8 {
            self.direct_error(Error::option("transfer.invalid"));
        } else {
            match self.direct.chunk(prop.value) {
                Ok(Some(paths)) => self.direct_event(Event::Drop(0, Ok(paths))),
                Ok(None) => (),
                Err(error) => self.direct_error(error),
            }
        }
        Ok(())
    }

    pub(super) fn direct_error(&mut self, error: Error) {
        // An invalid chunk poisons the entire transfer, even if the next
        // chunk happens to begin on a URI boundary.
        if self.direct.pending().is_some() {
            self.emit(Event::Drop(0, Err(error)));
            self.direct = Direct::Failed(stale());
        } else {
            self.direct = Direct::Failed(error);
        }
    }

    pub(super) fn forget_direct(&mut self) {
        if self.direct.pending().is_some() {
            self.emit(Event::Drop(0, Err(stale())));
        }
        self.direct = Direct::Empty;
    }

    pub(super) fn direct_event(&mut self, event: Event) {
        match event {
            Event::Drop(0, Ok(prefix)) => {
                if let Some(result) = self.direct.submit(prefix) {
                    self.emit(Event::Drop(0, result));
                }
            }
            Event::Leave(0) => {
                self.forget_direct();
                self.emit(event);
            }
            Event::Hover(0, ..) => self.emit(event),
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_delivery_never_trusts_the_gpui_prefix() {
        let paths = (0..400)
            .map(|i| PathBuf::from(format!("/目录/#% file {i}")))
            .collect::<Vec<_>>();
        let raw = taba_core::transfer::write_uris(&paths).unwrap();
        let prefix = &raw.as_bytes()[..4096];
        let end = prefix.iter().rposition(|b| *b == b'\n').unwrap();
        let presented = parse_uris(&prefix[..=end]).unwrap();
        assert!(presented.len() < paths.len());
        assert_eq!(direct_uris(raw.as_bytes(), &presented).unwrap(), paths);
        assert!(direct_uris(raw.as_bytes(), &paths[1..3]).is_err());
        assert!(direct_uris(b"file:///a", &[PathBuf::from("/b")]).is_err());
        for suffix in [
            "sftp://remote/item",
            "file:///bad%0",
            "file://host/dir",
            "file:///bad%2Fname",
        ] {
            assert!(direct_uris(format!("{raw}{suffix}").as_bytes(), &presented).is_err());
        }
    }

    #[test]
    fn early_drop_waits_for_the_last_chunk_and_checks_even_a_late_bad_uri() {
        for suffix in ["file:///b", "sftp://remote/b"] {
            let mut d = Direct::default();
            d.begin(0).unwrap();
            d.chunk(b"file:///a\r\n".to_vec()).unwrap();
            assert!(d.submit(vec![]).is_none());
            d.chunk(suffix.as_bytes().to_vec()).unwrap();
            let prefix = d.chunk(vec![]).unwrap().unwrap();
            let result = d.submit(prefix).unwrap();
            if suffix.starts_with("file:") {
                assert_eq!(result.unwrap(), [PathBuf::from("/a"), PathBuf::from("/b")]);
            } else {
                assert!(result.is_err());
            }
            assert!(d.submit(vec![]).unwrap().is_err());
        }
    }

    #[test]
    fn truncated_transfer_must_not_deliver_a_valid_prefix() {
        let mut d = Direct::default();
        d.begin(64).unwrap();
        d.chunk(b"file:///a\r\n".to_vec()).unwrap();
        assert!(d.chunk(vec![]).is_err());
    }

    #[test]
    fn only_bounded_complete_data_can_be_submitted() {
        let mut d = Direct::default();
        assert!(d.begin(MAX_BYTES + 1).is_err());
        d.begin(0).unwrap();
        assert!(d.begin(0).is_err());
        if let Direct::Reading { started, .. } = &mut d {
            *started -= TIMEOUT + Duration::from_secs(1);
        }
        assert!(d.expired());
        d.chunk(vec![1; MAX_BYTES]).unwrap();
        assert!(d.chunk(vec![1]).is_err());
        let mut failed = Direct::Failed(stale());
        assert!(failed.chunk(b"file:///b".to_vec()).is_err());
        assert!(failed.submit(vec![]).unwrap().is_err());
    }
}
