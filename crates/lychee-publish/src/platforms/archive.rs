use std::collections::HashSet;
use std::io::{self, Cursor, Read};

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
    let mut files = HashSet::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|_| invalid())?;
        let name = entry.name().strip_suffix('/').unwrap_or(entry.name());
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
        if !entry.is_dir() {
            files.insert(name.to_lowercase());
        }
        let size = entry.size();
        if io::copy(&mut entry.take(size.saturating_add(1)), &mut io::sink())
            .map_err(|_| PublishError::Input("corrupt ZIP member".into()))?
            != size
        {
            return Err(PublishError::Input("incorrect ZIP member size".into()));
        }
    }
    check_prefixes(&names, &files)
}

pub(super) fn check_prefixes(
    names: &HashSet<String>,
    files: &HashSet<String>,
) -> Result<(), PublishError> {
    for name in names {
        if name
            .match_indices('/')
            .any(|(i, _)| files.contains(&name[..i]))
        {
            return Err(PublishError::Input(format!(
                "ZIP file is also a directory: {name:?}"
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
            .any(|part| part.is_empty() || part.ends_with(['.', ' ']) || reserved_name(part))
}

fn reserved_name(part: &str) -> bool {
    let stem = part
        .split('.')
        .next()
        .unwrap_or(part)
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn zip(names: &[&str]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for name in names {
            writer.start_file(*name, opts).unwrap();
            writer.write_all(b"member payload").unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn rejects_corruption_even_in_non_toc_files() {
        let mut bytes = zip(&["Addon/Addon.toc", "Addon/file.lua"]);
        assert!(check_bytes(&bytes).is_ok());
        let body = bytes
            .windows(14)
            .rposition(|s| s == b"member payload")
            .unwrap();
        bytes[body] ^= 1;
        assert!(check_bytes(&bytes).is_err());

        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file(
                "Addon/file.lua",
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
        writer.write_all(b"repeat repeat repeat").unwrap();
        let mut bytes = writer.finish().unwrap().into_inner();
        let start = zip::ZipArchive::new(Cursor::new(&bytes))
            .unwrap()
            .by_index(0)
            .unwrap()
            .data_start() as usize;
        bytes[start] = 0xff; // Reserved DEFLATE block type.
        assert!(check_bytes(&bytes).is_err());
    }

    #[test]
    fn rejects_aliased_files_and_windows_device_paths() {
        for paths in [
            vec!["Addon", "addon/sub/file"],
            vec!["addon/file", "Addon"],
            vec!["NUL"],
            vec!["ok/nul.txt"],
            vec!["CoN/a"],
            vec!["ok/Lpt1.log"],
            vec!["COM¹.txt"],
        ] {
            assert!(check_bytes(&zip(&paths)).is_err(), "{paths:?}");
        }
        assert!(check_bytes(&zip(&["Console/a", "Addon/LPT10.txt"])).is_ok());
    }
}
