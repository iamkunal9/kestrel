//! SHA-256 via CommonCrypto (libSystem; not deprecated, unlike MD5/SHA-1).

use crate::PlatformError;
use std::io::Read;
use std::path::Path;

#[repr(C)]
struct Ctx {
    count: [u32; 2],
    hash: [u32; 8],
    wbuf: [u32; 16],
}

unsafe extern "C" {
    fn CC_SHA256_Init(c: *mut Ctx) -> i32;
    fn CC_SHA256_Update(c: *mut Ctx, data: *const u8, len: u32) -> i32;
    fn CC_SHA256_Final(md: *mut u8, c: *mut Ctx) -> i32;
}

struct Hasher(Ctx);

impl Hasher {
    fn new() -> Self {
        let mut ctx = Ctx {
            count: [0; 2],
            hash: [0; 8],
            wbuf: [0; 16],
        };
        // SAFETY: ctx is a correctly sized CC_SHA256_CTX.
        unsafe { CC_SHA256_Init(&mut ctx) };
        Self(ctx)
    }
    fn update(&mut self, data: &[u8]) {
        for chunk in data.chunks(u32::MAX as usize) {
            // SAFETY: chunk is a valid slice no longer than u32::MAX.
            unsafe { CC_SHA256_Update(&mut self.0, chunk.as_ptr(), chunk.len() as u32) };
        }
    }
    fn finish(mut self) -> [u8; 32] {
        let mut out = [0u8; 32];
        // SAFETY: out holds CC_SHA256_DIGEST_LENGTH bytes.
        unsafe { CC_SHA256_Final(out.as_mut_ptr(), &mut self.0) };
        out
    }
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h = Hasher::new();
    h.update(data);
    h.finish()
}

pub fn sha256_file(path: &Path) -> Result<[u8; 32], PlatformError> {
    let mut file =
        std::fs::File::open(path).map_err(|e| PlatformError(format!("{}: {e}", path.display())))?;
    let mut h = Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| PlatformError(format!("{}: {e}", path.display())))?;
        if n == 0 {
            return Ok(h.finish());
        }
        h.update(&buf[..n]);
    }
}
