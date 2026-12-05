//! Compute the same component digest while its captured bytes are streamed.
use std::io::{self, Write};

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
use sha2::{Digest, Sha256};

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[repr(C)]
struct Sha256 {
    // Matches CC_SHA256_CTX from CommonCrypto/CommonDigest.h.
    count: [u32; 2],
    hash: [u32; 8],
    wbuf: [u32; 16],
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
extern "C" {
    fn CC_SHA256_Init(context: *mut Sha256) -> std::ffi::c_int;
    fn CC_SHA256_Update(
        context: *mut Sha256,
        data: *const std::ffi::c_void,
        len: u32,
    ) -> std::ffi::c_int;
    fn CC_SHA256_Final(output: *mut u8, context: *mut Sha256) -> std::ffi::c_int;
}

pub(super) struct ComponentDigest(Sha256);

impl ComponentDigest {
    pub(super) fn new() -> io::Result<Self> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            let mut context = Sha256 {
                count: [0; 2],
                hash: [0; 8],
                wbuf: [0; 16],
            };
            // SAFETY: context is a writable CC_SHA256_CTX with the SDK's C layout.
            check(unsafe { CC_SHA256_Init(&mut context) })?;
            Ok(Self(context))
        }
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        Ok(Self(Sha256::new()))
    }

    pub(super) fn finish(self) -> io::Result<[u8; 32]> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            let mut context = self.0;
            let mut output = [0; 32];
            // SAFETY: output has CC_SHA256_DIGEST_LENGTH bytes and the context is initialized.
            check(unsafe { CC_SHA256_Final(output.as_mut_ptr(), &mut context) })?;
            Ok(output)
        }
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        Ok(self.0.finalize().into())
    }
}

impl Write for ComponentDigest {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        for chunk in bytes.chunks(u32::MAX as usize) {
            // SAFETY: the initialized context is exclusive and chunk contains len readable bytes.
            check(unsafe {
                CC_SHA256_Update(&mut self.0, chunk.as_ptr().cast(), chunk.len() as u32)
            })?;
        }
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn check(result: std::ffi::c_int) -> io::Result<()> {
    if result == 1 {
        Ok(())
    } else {
        Err(io::Error::other("CommonCrypto SHA-256 failed"))
    }
}
