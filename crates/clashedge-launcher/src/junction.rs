//! App/ClashEdge/data junction management.
//!
//! The portable package keeps user data at `<root>/Data` while the inner app
//! expects it next to itself (`App/ClashEdge/data`). A directory junction keeps
//! a single copy of the data without copying it on every start.

#![cfg(windows)]

use crate::data::move_contents;
use crate::platform::{create_junction, junction_target, normalize_path};
use anyhow::{bail, Context, Result};
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::Path;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// Verifies that the existing junction really points at the portable data
/// directory. A junction to a stale location would silently split user data.
pub(crate) fn validate_junction_target(link: &Path, target: &Path) -> Result<()> {
    let actual = junction_target(link).map(|path| normalize_path(&path));
    let expected = normalize_path(target);
    let matches = actual
        .as_ref()
        .map(|actual| {
            actual
                .to_string_lossy()
                .eq_ignore_ascii_case(&expected.to_string_lossy())
        })
        .unwrap_or(false);
    if !matches {
        bail!(
            "数据目录联接校验失败。\n预期: {}\n实际: {}\n请删除 App\\ClashEdge\\data 后重新运行。",
            expected.display(),
            actual
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "<解析失败>".to_string())
        );
    }
    Ok(())
}

/// Ensures `link` is a junction to `target`, migrating an existing real
/// directory into the target first. Idempotent.
pub(crate) fn ensure_data_junction(link: &Path, target: &Path) -> Result<()> {
    match fs::symlink_metadata(link) {
        Ok(metadata) if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
            if link.is_dir() {
                validate_junction_target(link, target)?;
                return Ok(());
            }
            fs::remove_dir(link).or_else(|_| fs::remove_file(link))?;
        }
        Ok(_) => {
            move_contents(link, target)
                .with_context(|| format!("migrate {} into {}", link.display(), target.display()))?;
            fs::remove_dir_all(link)?;
        }
        Err(_) => {}
    }
    create_junction(link, target)
}
