//! Read-only size calculation for marked folders. Called off the presentation thread.
use crate::*;
use std::{collections::HashSet, fs};

impl Catalog {
    pub fn selected_size(
        &self,
        marked: &HashSet<String>,
        control: &Control,
    ) -> Result<Option<u64>> {
        let mut bytes = 0u64;
        if let Some(archive) = &self.archive {
            if self.unsafe_reason.is_some() {
                return Ok(None);
            }
            // A search can show both the parent and the child. Count each
            // physical entry once, independent of the result order.
            for (i, item) in archive.entries.iter().enumerate() {
                if i % 256 == 0 {
                    control.check()?
                }
                if item.dir() {
                    continue;
                }
                let mut id = item.path.as_str();
                while !id.is_empty() {
                    if marked.contains(id) {
                        let Some(sum) = item.size.and_then(|v| bytes.checked_add(v)) else {
                            return Ok(None);
                        };
                        bytes = sum;
                        break;
                    }
                    id = parent_entry(id)
                }
            }
        } else {
            let mut stack = Vec::new();
            for id in marked {
                control.check()?;
                validate_component(id)?;
                stack.push(self.source.join(id));
            }
            while let Some(path) = stack.pop() {
                control.check()?;
                let Some(meta) = existing(&path)? else {
                    return Ok(None);
                };
                if meta.is_dir() {
                    let _guard = DirGuard::take(&path, false)?;
                    for child in fs::read_dir(&path)? {
                        control.check()?;
                        let child = child?;
                        let name = child.file_name();
                        let Some(name) = name.to_str() else {
                            return Ok(None);
                        };
                        validate_component(name)?;
                        let meta = child.metadata()?;
                        if reparse(&meta) {
                            return Ok(None);
                        }
                        if meta.is_dir() {
                            stack.push(child.path())
                        } else if meta.is_file() {
                            let Some(sum) = bytes.checked_add(meta.len()) else {
                                return Ok(None);
                            };
                            bytes = sum;
                        } else {
                            return Ok(None);
                        }
                    }
                } else if meta.is_file() {
                    let Some(sum) = bytes.checked_add(meta.len()) else {
                        return Ok(None);
                    };
                    bytes = sum;
                } else {
                    return Ok(None);
                }
            }
        }
        Ok(Some(bytes))
    }
}
