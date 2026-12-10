use std::{
    ffi::{CStr, c_char, c_void},
    io,
    ptr::null_mut,
};
use windows_sys::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    },
    w,
};

pub(super) type Handle = *mut c_void;
pub(super) type Status = *mut i32;
pub(super) type In = *const u16;
pub(super) type Out = *mut u16;
type Locale = *const c_char;
pub(super) type Close = unsafe extern "C" fn(Handle);
struct Module(HMODULE);
impl Drop for Module {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}

macro_rules! api {
    ($vis:vis $table:ident { $($name:ident($($arg:ty),*) $(-> $ret:ty)?;)+ }) => {
        #[allow(non_snake_case)]
        $vis struct $table {
            _module: Module,
            $(pub $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)+
        }
        impl $table {
            pub fn load() -> io::Result<Self> {
                // SAFETY: the table owns the System32 DLL backing its typed ICU exports.
                unsafe {
                    let dll = LoadLibraryExW(w!("icu.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
                    if dll.is_null() { return Err(io::Error::last_os_error()); }
                    let module = Module(dll);
                    Ok(Self {
                        $($name: {
                            let name = CStr::from_bytes_with_nul(concat!(stringify!($name), "\0").as_bytes())
                                .expect("static ICU export name");
                            let ptr = GetProcAddress(dll, name.as_ptr().cast())
                                .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, stringify!($name)))?;
                            std::mem::transmute::<unsafe extern "system" fn() -> isize,
                                                 unsafe extern "C" fn($($arg),*) $(-> $ret)?>(ptr)
                        },)+
                        _module: module,
                    })
                }
            }
        }
    };
}
api! { pub(crate) Collation {
    ucol_open(Locale,Status)->Handle;
    ucol_strcollUTF8(*const c_void,Locale,i32,Locale,i32,Status)->i32;
    ucol_close(Handle);
}}
api! { pub(super) Api {
    u_getVersion(*mut u8);
    u_errorName(i32)->Locale;
    uloc_forLanguageTag(Locale,*mut c_char,i32,Status,Status)->i32;
    uloc_getDisplayName(Locale,Locale,Out,i32,Status)->i32;
    unum_open(i32,In,i32,Locale,Handle,Status)->Handle;
    unum_close(Handle);
    unum_setAttribute(Handle,i32,i32);
    unum_setTextAttribute(Handle,i32,In,i32,Status);
    unum_formatDouble(Handle,f64,Out,i32,Handle,Status)->i32;
    unum_parseDouble(Handle,In,i32,Status,Status)->f64;
    unum_parseDoubleCurrency(Handle,In,i32,Status,Out,Status)->f64;
    ucurr_isAvailable(In,f64,f64,Status)->i8;
    ucurr_getName(In,Locale,i32,*mut i8,Status,Status)->In;
    ucurr_getDefaultFractionDigits(In,Status)->i32;
    ucal_getCanonicalTimeZoneID(In,i32,Out,i32,*mut i8,Status)->i32;
    udat_open(i32,i32,Locale,In,i32,In,i32,Status)->Handle;
    udat_format(Handle,f64,Out,i32,Handle,Status)->i32;
    udat_close(Handle);
    unumf_openForSkeletonAndLocale(In,i32,Locale,Status)->Handle;
    unumf_close(Handle);
    unumf_openResult(Status)->Handle;
    unumf_closeResult(Handle);
    unumf_formatDouble(Handle,f64,Handle,Status);
    unumf_resultToString(Handle,Out,i32,Status)->i32;
    ulistfmt_openForType(Locale,i32,i32,Status)->Handle;
    ulistfmt_close(Handle);
    ulistfmt_format(Handle,*const In,*const i32,i32,Out,i32,Status)->i32;
    utrans_openU(In,i32,i32,In,i32,Handle,Status)->Handle;
    utrans_close(Handle);
    utrans_transUChars(Handle,Out,Status,i32,i32,Status,Status);
    ucol_open(Locale,Status)->Handle;
    ucol_close(Handle);
    ucol_setStrength(Handle,i32);
    ucol_setAttribute(Handle,i32,i32,Status);
    usearch_openFromCollator(In,i32,In,i32,Handle,Handle,Status)->Handle;
    usearch_close(Handle);
    usearch_first(Handle,Status)->i32;
    usearch_next(Handle,Status)->i32;
    usearch_getMatchedLength(Handle)->i32;
}}
