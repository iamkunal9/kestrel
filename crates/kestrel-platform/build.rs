//! Compiles the Swift speech shim (ADR-0021, ADR-0032) when the `voice` feature is on and
//! the target is macOS. Needs only `swiftc` from the Command Line Tools.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // `flavor::IS_DEV` reads this at compile time (ADR-0071).
    println!("cargo:rerun-if-env-changed=KESTREL_FLAVOR");
    let voice = std::env::var_os("CARGO_FEATURE_VOICE").is_some();
    let macos = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    if !(voice && macos) {
        return;
    }
    let src = "swift/SpeechShim.swift";
    println!("cargo:rerun-if-changed={src}");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => "x86_64",
        _ => "arm64",
    };
    // macOS 14 floor (ADR-0022); SpeechAnalyzer symbols are weak-linked behind #available(26).
    let target = format!("{arch}-apple-macos14.0");
    let lib = out.join("libkestrelspeech.a");
    let status = Command::new("xcrun")
        .args([
            "swiftc",
            "-O",
            "-wmo",
            "-parse-as-library",
            "-swift-version",
            "5",
        ])
        .args(["-emit-library", "-static", "-module-name", "KestrelSpeech"])
        .args(["-target", &target, "-o"])
        .arg(&lib)
        .arg(src)
        .status()
        .expect("running swiftc (install the Xcode Command Line Tools)");
    assert!(status.success(), "swiftc failed to build {src}");

    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=kestrelspeech");
    // Link against the SDK's .tbd stubs, which name absolute /usr/lib/swift install paths.
    // Exception: for deployment targets below macOS 15 the Concurrency stub redirects to
    // `@rpath/libswift_Concurrency.dylib` ($ld$previous), and rustc links for macOS 11 by
    // default. A dependency's build script cannot add `-rpath /usr/lib/swift` to the final
    // binary, so stage a copy of that stub with the OS path instead (the library ships in
    // the OS since macOS 12; our floor is 14, ADR-0022).
    if let Some(sdk) = tool_output(&["--show-sdk-path"]) {
        let stubs = out.join("swift-stubs");
        std::fs::create_dir_all(&stubs).unwrap();
        let name = "libswift_Concurrency.tbd";
        if let Ok(tbd) = std::fs::read_to_string(format!("{sdk}/usr/lib/swift/{name}")) {
            let patched = tbd.replace("$ld$previous$@rpath/", "$ld$previous$/usr/lib/swift/");
            std::fs::write(stubs.join(name), patched).unwrap();
        }
        println!("cargo:rustc-link-search=native={}", stubs.display());
        println!("cargo:rustc-link-search=native={sdk}/usr/lib/swift");
    }
    for fw in [
        "Speech",
        "AVFoundation",
        "AVFAudio",
        "CoreMedia",
        "Foundation",
    ] {
        println!("cargo:rustc-link-lib=framework={fw}");
    }
}

fn tool_output(args: &[&str]) -> Option<String> {
    let out = Command::new("xcrun").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
