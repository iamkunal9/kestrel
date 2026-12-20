//! Self-update primitives via Security.framework and libc (ADR-0064): ECDSA P-256
//! verification of the update manifest, code-signature checks of a downloaded bundle
//! against the running app's designated requirement, atomic swap, relaunch.

use crate::PlatformError;
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::data::{CFData, CFDataRef};
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::error::{CFError, CFErrorRef};
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use core_foundation::url::{CFURL, CFURLRef};
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

type SecKeyRef = CFTypeRef;
type SecCodeRef = CFTypeRef;
type SecStaticCodeRef = CFTypeRef;
type SecRequirementRef = CFTypeRef;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecAttrKeyType: CFStringRef;
    static kSecAttrKeyTypeECSECPrimeRandom: CFStringRef;
    static kSecAttrKeyClass: CFStringRef;
    static kSecAttrKeyClassPublic: CFStringRef;
    static kSecAttrKeySizeInBits: CFStringRef;
    static kSecKeyAlgorithmECDSASignatureMessageX962SHA256: CFStringRef;
    fn SecKeyCreateWithData(
        data: CFDataRef,
        attributes: CFDictionaryRef,
        error: *mut CFErrorRef,
    ) -> SecKeyRef;
    fn SecKeyVerifySignature(
        key: SecKeyRef,
        algorithm: CFStringRef,
        signed: CFDataRef,
        signature: CFDataRef,
        error: *mut CFErrorRef,
    ) -> u8;
    fn SecCodeCopySelf(flags: u32, code: *mut SecCodeRef) -> i32;
    fn SecCodeCopyDesignatedRequirement(
        code: SecStaticCodeRef,
        flags: u32,
        requirement: *mut SecRequirementRef,
    ) -> i32;
    fn SecStaticCodeCreateWithPath(path: CFURLRef, flags: u32, code: *mut SecStaticCodeRef) -> i32;
    fn SecStaticCodeCheckValidityWithErrors(
        code: SecStaticCodeRef,
        flags: u32,
        requirement: SecRequirementRef,
        errors: *mut CFErrorRef,
    ) -> i32;
    fn SecRequirementCreateWithString(
        text: CFStringRef,
        flags: u32,
        requirement: *mut SecRequirementRef,
    ) -> i32;
    fn SecCopyErrorMessageString(status: i32, reserved: *mut std::ffi::c_void) -> CFStringRef;
}

const CS_CHECK_ALL_ARCHITECTURES: u32 = 1 << 0;
const CS_CHECK_NESTED_CODE: u32 = 1 << 3;
const CS_STRICT_VALIDATE: u32 = 1 << 4;
/// errSecCSReqFailed: valid signature, but the requirement (our signer) is not met.
const ERR_CS_REQ_FAILED: i32 = -67050;

/// Owns a +1 Core Foundation reference from a Create/Copy call.
struct Owned(CFTypeRef);

impl Owned {
    fn new(r: CFTypeRef) -> Option<Self> {
        (!r.is_null()).then(|| Self(r))
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: created by a Create/Copy function, released exactly once.
        unsafe { core_foundation::base::CFRelease(self.0) }
    }
}

fn take_error(e: CFErrorRef) -> String {
    if e.is_null() {
        return "unknown error".into();
    }
    // SAFETY: a +1 CFError returned through an out-parameter.
    let e = unsafe { CFError::wrap_under_create_rule(e) };
    e.description().to_string()
}

fn status_error(what: &str, status: i32) -> PlatformError {
    // SAFETY: returns a +1 CFString or null.
    let msg = unsafe { SecCopyErrorMessageString(status, std::ptr::null_mut()) };
    let text = if msg.is_null() {
        format!("OSStatus {status}")
    } else {
        // SAFETY: +1 CFString from a Copy function.
        unsafe { CFString::wrap_under_create_rule(msg) }.to_string()
    };
    PlatformError(format!("{what}: {text}"))
}

fn constant(k: CFStringRef) -> CFString {
    // SAFETY: Security framework constants are valid, immortal CFStrings.
    unsafe { CFString::wrap_under_get_rule(k) }
}

pub fn verify_signature(public_key: &[u8], message: &[u8], sig_der: &[u8]) -> bool {
    // X9.63 uncompressed P-256 point: 0x04 ‖ X (32) ‖ Y (32).
    if public_key.len() != 65 || public_key[0] != 0x04 {
        return false;
    }
    // SAFETY: reading framework constants.
    let attrs: CFDictionary<CFString, CFType> = unsafe {
        CFDictionary::from_CFType_pairs(&[
            (
                constant(kSecAttrKeyType),
                constant(kSecAttrKeyTypeECSECPrimeRandom).as_CFType(),
            ),
            (
                constant(kSecAttrKeyClass),
                constant(kSecAttrKeyClassPublic).as_CFType(),
            ),
            (
                constant(kSecAttrKeySizeInBits),
                CFNumber::from(256i32).as_CFType(),
            ),
        ])
    };
    let key_data = CFData::from_buffer(public_key);
    let mut err: CFErrorRef = std::ptr::null_mut();
    // SAFETY: valid CFData/CFDictionary; on success returns a +1 SecKey.
    let key = unsafe {
        SecKeyCreateWithData(
            key_data.as_concrete_TypeRef(),
            attrs.as_concrete_TypeRef(),
            &mut err,
        )
    };
    let Some(key) = Owned::new(key) else {
        log::warn!("update: bad public key: {}", take_error(err));
        return false;
    };
    let signed = CFData::from_buffer(message);
    let signature = CFData::from_buffer(sig_der);
    let mut err: CFErrorRef = std::ptr::null_mut();
    // SAFETY: live key and data objects; the algorithm constant is immortal.
    let ok = unsafe {
        SecKeyVerifySignature(
            key.0,
            kSecKeyAlgorithmECDSASignatureMessageX962SHA256,
            signed.as_concrete_TypeRef(),
            signature.as_concrete_TypeRef(),
            &mut err,
        )
    };
    if ok == 0 && !err.is_null() {
        // Expected for a forged or corrupt signature; the error itself is just "invalid".
        drop(take_error(err));
    }
    ok != 0
}

pub fn running_bundle() -> Option<PathBuf> {
    // …/Kestrel.app/Contents/MacOS/kestrel
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let app = exe.parent()?.parent()?.parent()?;
    (app.extension()? == "app").then(|| app.to_path_buf())
}

fn static_code(app: &Path) -> Result<Owned, PlatformError> {
    let url = CFURL::from_path(app, true)
        .ok_or_else(|| PlatformError(format!("bad path {}", app.display())))?;
    let mut code: SecStaticCodeRef = std::ptr::null();
    // SAFETY: valid CFURL; on success `code` is a +1 SecStaticCode.
    let status = unsafe { SecStaticCodeCreateWithPath(url.as_concrete_TypeRef(), 0, &mut code) };
    if status != 0 {
        return Err(status_error("read signature", status));
    }
    Owned::new(code).ok_or_else(|| PlatformError("read signature: no code object".into()))
}

fn check_against(app: &Path, requirement: &Owned) -> Result<(), PlatformError> {
    let code = static_code(app)?;
    let mut err: CFErrorRef = std::ptr::null_mut();
    // SAFETY: live static code and requirement objects.
    let status = unsafe {
        SecStaticCodeCheckValidityWithErrors(
            code.0,
            CS_CHECK_ALL_ARCHITECTURES | CS_CHECK_NESTED_CODE | CS_STRICT_VALIDATE,
            requirement.0,
            &mut err,
        )
    };
    if status == ERR_CS_REQ_FAILED {
        if !err.is_null() {
            drop(take_error(err));
        }
        return Err(PlatformError(
            "the update is not signed by the same developer as this copy of Kestrel".into(),
        ));
    }
    if status != 0 {
        let detail = if err.is_null() {
            status_error("signature check", status).0
        } else {
            format!("signature check: {}", take_error(err))
        };
        return Err(PlatformError(detail));
    }
    Ok(())
}

pub fn check_same_signer(app: &Path) -> Result<(), PlatformError> {
    let mut me: SecCodeRef = std::ptr::null();
    // SAFETY: out-parameter receives a +1 SecCode for this process.
    let status = unsafe { SecCodeCopySelf(0, &mut me) };
    if status != 0 {
        return Err(status_error("own signature", status));
    }
    let me = Owned::new(me).ok_or_else(|| PlatformError("own signature: none".into()))?;
    let mut req: SecRequirementRef = std::ptr::null();
    // SAFETY: SecCode is a SecStaticCode subtype for this call; `req` receives a +1 object.
    let status = unsafe { SecCodeCopyDesignatedRequirement(me.0, 0, &mut req) };
    if status != 0 {
        return Err(status_error("own designated requirement", status));
    }
    let req = Owned::new(req).ok_or_else(|| PlatformError("no designated requirement".into()))?;
    check_against(app, &req)
}

pub fn check_requirement(app: &Path, requirement: &str) -> Result<(), PlatformError> {
    let text = CFString::new(requirement);
    let mut req: SecRequirementRef = std::ptr::null();
    // SAFETY: valid CFString; `req` receives a +1 object on success.
    let status = unsafe { SecRequirementCreateWithString(text.as_concrete_TypeRef(), 0, &mut req) };
    if status != 0 {
        return Err(status_error("requirement", status));
    }
    let req = Owned::new(req).ok_or_else(|| PlatformError("requirement: none".into()))?;
    check_against(app, &req)
}

fn c_path(p: &Path) -> Result<CString, PlatformError> {
    CString::new(p.as_os_str().as_bytes())
        .map_err(|_| PlatformError(format!("bad path {}", p.display())))
}

pub fn swap(a: &Path, b: &Path) -> Result<(), PlatformError> {
    let (ca, cb) = (c_path(a)?, c_path(b)?);
    // SAFETY: two valid NUL-terminated paths.
    let rc = unsafe { libc::renamex_np(ca.as_ptr(), cb.as_ptr(), libc::RENAME_SWAP) };
    if rc != 0 {
        return Err(PlatformError(format!(
            "swap {} ↔ {}: {}",
            a.display(),
            b.display(),
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}

pub fn writable(dir: &Path) -> bool {
    let Ok(c) = c_path(dir) else {
        return false;
    };
    // SAFETY: valid NUL-terminated path.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

pub fn relaunch_after_exit(app: &Path) -> Result<(), PlatformError> {
    // Waiting for our pid keeps the single-instance lock (ADR-0045) from bouncing the new
    // launch back to us. Everything goes in as arguments, never into the script text.
    // `open` starts apps with the login session's environment, so a test run's HOME and
    // KESTREL_* variables are passed on explicitly to keep the new copy isolated too.
    let mut open_args: Vec<std::ffi::OsString> = Vec::new();
    for (k, v) in std::env::vars_os() {
        let keep = k == "HOME" || k.to_string_lossy().starts_with("KESTREL_");
        if keep {
            let mut pair = k.clone();
            pair.push("=");
            pair.push(&v);
            open_args.push("--env".into());
            open_args.push(pair);
        }
    }
    open_args.push(app.as_os_str().to_owned());
    std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"pid=$1; shift; i=0; while kill -0 "$pid" 2>/dev/null && [ $i -lt 150 ]; do sleep 0.2; i=$((i+1)); done; exec /usr/bin/open "$@""#)
        .arg("kestrel-relaunch")
        .arg(std::process::id().to_string())
        .args(open_args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| PlatformError(format!("relaunch: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    // Generated once with:
    //   openssl ecparam -name prime256v1 -genkey -noout -out k.pem
    //   openssl ec -in k.pem -pubout -outform DER | tail -c 65 | xxd -p -c 200
    //   printf 'kestrel update test' | openssl dgst -sha256 -sign k.pem | xxd -p -c 200
    const PUB: &str = "04e72c36c96c9f626c81484167246711d8b1490578db1e573c53c9b6644371adbf5dd23c412f0898bcb3c92881abdd92ff1eb255a48e08d1adfa4a591f55a38bcb";
    const SIG: &str = "3045022100c65cf5754066da145ace2ab25fd86d7071a857807ff04fbfa6ae1be572156815022076e8ebb0c0eddc41cc67fe2014c32900b911c89d8b02dace8e58e1ac058cef8a";

    #[test]
    fn verifies_openssl_signature() {
        let (key, sig) = (unhex(PUB), unhex(SIG));
        assert!(verify_signature(&key, b"kestrel update test", &sig));
        assert!(!verify_signature(&key, b"kestrel update tesT", &sig));
        let mut bad = sig.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(!verify_signature(&key, b"kestrel update test", &bad));
    }

    #[test]
    fn rejects_garbage_key_and_signature() {
        assert!(!verify_signature(&unhex(PUB), b"x", b"not a signature"));
        assert!(!verify_signature(b"short", b"x", b"y"));
        // Right shape, not a point on the curve: exercises SecKeyCreateWithData's error path.
        let mut off_curve = vec![0x04];
        off_curve.extend([0x11; 64]);
        assert!(!verify_signature(&off_curve, b"x", b"y"));
    }

    #[test]
    fn system_app_meets_apple_anchor_but_not_ours() {
        let calc = Path::new("/System/Applications/Calculator.app");
        check_requirement(calc, "anchor apple").unwrap();
        let err = check_requirement(calc, r#"identifier "dev.kestrel.Kestrel""#).unwrap_err();
        assert!(err.0.contains("same developer"), "{err}");
    }

    #[test]
    fn swap_exchanges_directories() {
        let dir = std::env::temp_dir().join(format!("kestrel-swap-{}", std::process::id()));
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("f"), "A").unwrap();
        std::fs::write(b.join("f"), "B").unwrap();
        swap(&a, &b).unwrap();
        assert_eq!(std::fs::read_to_string(a.join("f")).unwrap(), "B");
        assert_eq!(std::fs::read_to_string(b.join("f")).unwrap(), "A");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
