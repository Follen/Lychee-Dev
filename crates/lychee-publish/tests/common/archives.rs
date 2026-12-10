use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;

pub fn zip<B: AsRef<[u8]>>(members: &[(&str, B)]) -> Vec<u8> {
    zip_with_options(members, SimpleFileOptions::default())
}

pub fn zip_with_options<B: AsRef<[u8]>>(
    members: &[(&str, B)],
    options: SimpleFileOptions,
) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, contents) in members {
        writer.start_file(*name, options).unwrap();
        writer.write_all(contents.as_ref()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}
