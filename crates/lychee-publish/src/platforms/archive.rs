use std::collections::HashSet;
use std::io::Cursor;

use crate::{Artifact, PublishError};

pub(super) fn check(artifact: &Artifact) -> Result<(), PublishError> {
    check_bytes(artifact.bytes())
}

pub(super) fn check_bytes(bytes: &[u8]) -> Result<(), PublishError> {
    let invalid = || PublishError::Input("invalid ZIP central directory".into());
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| invalid())?;
    check_entries(bytes, &mut archive)
}

pub(super) fn check_entries(
    bytes: &[u8],
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
) -> Result<(), PublishError> {
    let invalid = || PublishError::Input("invalid ZIP central directory".into());
    let directory = usize::try_from(archive.central_directory_start())
        .ok()
        .and_then(|start| bytes.get(start..))
        .ok_or_else(invalid)?;
    if archive.is_empty() || directory_entries(directory) != Some(archive.len()) {
        return Err(invalid());
    }
    let mut names = HashSet::new();
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index).map_err(|_| invalid())?;
        let name = entry.name().trim_end_matches('/');
        if entry.is_symlink() || !safe_member(name) {
            return Err(PublishError::Input(format!(
                "unsafe ZIP member path: {name:?}"
            )));
        }
        if !names.insert(name.to_lowercase()) {
            return Err(PublishError::Input(format!(
                "duplicate ZIP member path: {name:?}"
            )));
        }
    }
    Ok(())
}

fn directory_entries(mut directory: &[u8]) -> Option<usize> {
    // zip 2.6.1 merges exact names before exposing either index or name lookup.
    let mut count = 0;
    while directory.starts_with(b"PK\x01\x02") {
        let lengths = directory.get(28..34)?;
        let name = u16::from_le_bytes([lengths[0], lengths[1]]);
        let extra = u16::from_le_bytes([lengths[2], lengths[3]]);
        let comment = u16::from_le_bytes([lengths[4], lengths[5]]);
        directory =
            directory.get(46 + usize::from(name) + usize::from(extra) + usize::from(comment)..)?;
        count += 1;
    }
    Some(count)
}

pub(super) fn safe_member(name: &str) -> bool {
    !name.contains(['\\', '<', '>', ':', '"', '|', '?', '*'])
        && !name.chars().any(char::is_control)
        && !name
            .split('/')
            .any(|part| matches!(part, "" | "." | "..") || part.ends_with(['.', ' ']))
}
