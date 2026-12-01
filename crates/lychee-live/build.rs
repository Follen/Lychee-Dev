use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

fn collect(root: &Path, directory: &Path, files: &mut Vec<(String, PathBuf)>) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            collect(root, &path, files)?;
        } else if kind.is_file() {
            let name = path
                .strip_prefix(root)
                .expect("under addon root")
                .to_string_lossy()
                .replace('\\', "/");
            files.push((name, path));
        } else {
            return Err(io::Error::other("unexpected addon file type"));
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("Cargo crate directory"));
    let addon = manifest.join("../../addon").canonicalize()?;
    println!("cargo:rerun-if-changed=../../addon");
    let mut files = Vec::new();
    collect(&addon, &addon, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut generated = String::from("const ADDON_FILES: &[(&str, &[u8])] = &[\n");
    for (name, path) in files {
        generated.push_str(&format!("    ({name:?}, include_bytes!({path:?})),\n"));
    }
    generated.push_str("];\n");
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    fs::write(output.join("addon.rs"), generated)
}
