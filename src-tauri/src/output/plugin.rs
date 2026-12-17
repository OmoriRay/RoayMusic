//! Trusted native DLLs only. C ABI v1 (cdecl), UTF-8 static name, null on open failure.
//! uint32_t aura_output_api_version(void); const char *aura_output_name(void);
//! void *aura_output_open(uint32_t rate, uint32_t channels, uint32_t bits, uint32_t exclusive);
//! int32_t aura_output_write(void *, const float *interleaved, uint32_t frames);
//! void aura_output_close(void *);
//! Host passes bits=32, exclusive=1. Write consumes all frames synchronously with
//! device backpressure, returns 0 on success. Do not retain the sample pointer.
use anyhow::{ensure, Context, Result};
use std::{
    ffi::{c_char, c_void, CStr},
    fs,
    path::{Path, PathBuf},
};
use windows::{
    core::{HSTRING, PCSTR},
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::LibraryLoader::{GetProcAddress, LoadLibraryW},
    },
};

pub fn paths(dir: &Path) -> Result<Vec<PathBuf>> {
    fs::create_dir_all(dir)?;
    let mut files = vec![];
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
        {
            files.push(path)
        }
    }
    files.sort();
    Ok(files)
}
struct Library(HMODULE);
impl Drop for Library {
    fn drop(&mut self) {
        if let Err(e) = unsafe { FreeLibrary(self.0) } {
            eprintln!("FreeLibrary: {e}")
        }
    }
}
type Open = unsafe extern "C" fn(u32, u32, u32, u32) -> *mut c_void;
type Write = unsafe extern "C" fn(*mut c_void, *const f32, u32) -> i32;
type Close = unsafe extern "C" fn(*mut c_void);
pub struct Plugin {
    _lib: Library,
    pub name: String,
    open: Open,
    write: Write,
    close: Close,
    handle: *mut c_void,
}
impl Plugin {
    pub fn load(path: &Path) -> Result<Self> {
        unsafe {
            let lib = Library(LoadLibraryW(&HSTRING::from(path))?);
            macro_rules! symbol {
                ($name:literal,$ty:ty) => {{
                    let ptr =
                        GetProcAddress(lib.0, PCSTR(concat!("aura_output_", $name, "\0").as_ptr()))
                            .context(concat!("缺少 aura_output_", $name))?;
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(ptr)
                }};
            }
            ensure!(
                symbol!("api_version", unsafe extern "C" fn() -> u32)() == 1,
                "插件版本不兼容"
            );
            let name = symbol!("name", unsafe extern "C" fn() -> *const c_char)();
            ensure!(!name.is_null(), "插件名称为空");
            Ok(Self {
                name: CStr::from_ptr(name).to_str()?.to_owned(),
                open: symbol!("open", Open),
                write: symbol!("write", Write),
                close: symbol!("close", Close),
                handle: std::ptr::null_mut(),
                _lib: lib,
            })
        }
    }
    pub fn start(dir: &Path, selected: &str, rate: u32, channels: u16) -> Result<Self> {
        let mut errors = vec![];
        for path in paths(dir)? {
            if !selected.is_empty() && path != Path::new(selected) {
                continue;
            }
            match Self::load(&path) {
                Ok(mut p) => {
                    p.handle = unsafe { (p.open)(rate, channels.into(), 32, 1) };
                    if !p.handle.is_null() {
                        return Ok(p);
                    }
                    errors.push(format!("{} 打开失败", p.name))
                }
                Err(e) => errors.push(format!("{}: {e}", path.display())),
            }
        }
        ensure!(!errors.is_empty(), "未找到可用的输出插件");
        anyhow::bail!("{}", errors.join(" · "))
    }
    pub fn send(&self, samples: &[f32], frames: u32) -> Result<()> {
        let result = unsafe { (self.write)(self.handle, samples.as_ptr(), frames) };
        ensure!(result == 0, "{} 写入失败 ({result})", self.name);
        Ok(())
    }
}
impl Drop for Plugin {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.close)(self.handle) }
        }
    }
}
