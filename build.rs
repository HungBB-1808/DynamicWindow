//! Biên dịch shader lúc build, để bản chạy không phải nạp bộ biên dịch HLSL.
use std::{env, ffi::c_void, fs, path::Path, ptr};

#[link(name = "d3dcompiler_47", kind = "raw-dylib")]
extern "system" {
    fn D3DCompile(
        src: *const c_void, len: usize, name: *const u8, defines: *const c_void,
        include: *const c_void, entry: *const u8, target: *const u8,
        flags1: u32, flags2: u32, code: *mut *mut Blob, errors: *mut *mut Blob,
    ) -> i32;
}

#[repr(C)]
struct Blob { vtbl: *const BlobVtbl }
#[repr(C)]
struct BlobVtbl {
    query: usize, add_ref: usize, release: usize,
    ptr: unsafe extern "system" fn(*mut Blob) -> *const u8,
    size: unsafe extern "system" fn(*mut Blob) -> usize,
}

unsafe fn bytes(b: *mut Blob) -> Vec<u8> {
    if b.is_null() { return Vec::new(); }
    let v = &*(*b).vtbl;
    std::slice::from_raw_parts((v.ptr)(b), (v.size)(b)).to_vec()
}

fn main() {
    println!("cargo:rerun-if-changed=shaders/glass.hlsl");
    let src = fs::read("shaders/glass.hlsl").unwrap();
    let out = env::var("OUT_DIR").unwrap();
    for (entry, target, file) in [("vs\0", "vs_5_0\0", "vs.cso"), ("ps\0", "ps_5_0\0", "ps.cso")] {
        unsafe {
            let (mut code, mut err) = (ptr::null_mut(), ptr::null_mut());
            // 1 << 15 = D3DCOMPILE_OPTIMIZATION_LEVEL3
            let hr = D3DCompile(src.as_ptr().cast(), src.len(), ptr::null(), ptr::null(), ptr::null(),
                entry.as_ptr(), target.as_ptr(), 1 << 15, 0, &mut code, &mut err);
            if hr < 0 { panic!("glass.hlsl: {}", String::from_utf8_lossy(&bytes(err))); }
            fs::write(Path::new(&out).join(file), bytes(code)).unwrap();
        }
    }
}
