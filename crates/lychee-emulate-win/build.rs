fn main() {
    println!("cargo:rerun-if-changed=src/render/quad.hlsl");
    if std::env::var("TARGET").as_deref() == Ok("x86_64-pc-windows-msvc") {
        #[cfg(windows)]
        compiler::build().expect("compiling D3D11 UI shaders");
        #[cfg(not(windows))]
        panic!("Windows host required for native shader compilation");
    }
}

#[cfg(windows)]
mod compiler {
    use std::{ffi::c_void, path::PathBuf};
    use windows::{
        Win32::{
            Foundation::FreeLibrary,
            Graphics::Direct3D::ID3DBlob,
            System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        },
        core::{HRESULT, Interface, PCSTR, s, w},
    };

    type Compile = unsafe extern "system" fn(
        *const c_void,
        usize,
        PCSTR,
        *const c_void,
        *mut c_void,
        PCSTR,
        PCSTR,
        u32,
        u32,
        *mut *mut c_void,
        *mut *mut c_void,
    ) -> HRESULT;

    pub(super) fn build() -> Result<(), Box<dyn std::error::Error>> {
        let src = std::fs::read("src/render/quad.hlsl")?;
        let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("missing output directory")?);
        unsafe {
            let module =
                LoadLibraryExW(w!("d3dcompiler_47.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
            let compile: Compile = std::mem::transmute(
                GetProcAddress(module, s!("D3DCompile")).ok_or("D3DCompile missing")?,
            );
            for (entry, target, name) in [
                (s!("vs_main"), s!("vs_5_0"), "quad.vs"),
                (s!("ps_main"), s!("ps_5_0"), "quad.ps"),
                (s!("vs_post"), s!("vs_5_0"), "post.vs"),
                (s!("ps_post"), s!("ps_5_0"), "post.ps"),
            ] {
                let mut code = std::ptr::null_mut();
                let mut errors = std::ptr::null_mut();
                let hr = compile(
                    src.as_ptr().cast(),
                    src.len(),
                    s!("quad.hlsl"),
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    entry,
                    target,
                    1 << 11,
                    0,
                    &mut code,
                    &mut errors,
                );
                if !errors.is_null() {
                    let msg = ID3DBlob::from_raw(errors);
                    eprintln!("{}", String::from_utf8_lossy(bytes(&msg)));
                }
                hr.ok()?;
                let code = ID3DBlob::from_raw(code);
                std::fs::write(out.join(name), bytes(&code))?;
            }
            FreeLibrary(module)?;
        }
        Ok(())
    }
    fn bytes(blob: &ID3DBlob) -> &[u8] {
        unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
    }
}
