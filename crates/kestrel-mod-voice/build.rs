//! Builds the vendored tstt speech engine (ADR-0068) when the `local` feature is on,
//! mirroring upstream's Makefile: the shared sources once, the matrix kernels once per
//! instruction set; `dispatch.c` picks a kernel table from the CPU at runtime.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_LOCAL").is_none() {
        return;
    }
    build_tstt();
}

/// (source file, kernel table name, extra compiler flags)
#[cfg(feature = "local")]
type Kernel = (&'static str, &'static str, Vec<&'static str>);

#[cfg(feature = "local")]
fn build_tstt() {
    let dir = std::path::Path::new("vendor/tstt/src");
    println!("cargo:rerun-if-changed=vendor/tstt/src");
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let base = || {
        let mut b = cc::Build::new();
        b.std("c99")
            .opt_level(3)
            .warnings(false)
            .flag_if_supported("-Wno-unused-function")
            .include(dir);
        b
    };
    let (dispatch, base_march, kernels): (&str, Option<&str>, Vec<Kernel>) = match arch.as_str() {
        "aarch64" => (
            "TSTT_DISPATCH_ARM64",
            Some("-march=armv8-a"),
            vec![
                (
                    "kernels.c",
                    "tstt_kernels_neon",
                    vec![
                        "-march=armv8-a",
                        "-DTSTT_NO_DOTPROD",
                        "-DTSTT_EMIT_ARM64_TABLES",
                    ],
                ),
                (
                    "kernels_arm64_sdot.c",
                    "tstt_kernels_dotprod",
                    vec!["-march=armv8.2-a+dotprod"],
                ),
                (
                    "kernels_arm64_fp16.c",
                    "tstt_kernels_fp16",
                    vec!["-march=armv8.2-a+dotprod+fp16"],
                ),
            ],
        ),
        "x86_64" => (
            "TSTT_DISPATCH_X86",
            None,
            vec![
                ("kernels.c", "tstt_kernels_base", vec![]),
                (
                    "kernels.c",
                    "tstt_kernels_avx2",
                    vec!["-mavx2", "-mfma", "-DTSTT_EMIT_X86_VNNI_TABLE"],
                ),
                (
                    "kernels_x86_vnni.c",
                    "tstt_kernels_vnni",
                    vec!["-mavx2", "-mfma", "-mavxvnni"],
                ),
            ],
        ),
        other => panic!("the local speech engine supports aarch64 and x86_64, not {other}"),
    };
    let mut core = base();
    core.define(dispatch, None).define("TSTT_COHERE", None);
    if let Some(m) = base_march {
        core.flag(m);
    }
    for f in ["frontend.c", "model.c", "dispatch.c", "threads.c"] {
        core.file(dir.join(f));
    }
    core.compile("tstt");
    // One static library per kernel table: the same file is built twice on x86-64, so
    // the objects need distinct archives.
    for (file, name, flags) in kernels {
        let mut k = base();
        k.define("TSTT_KNAME", name).file(dir.join(file));
        for f in flags {
            k.flag(f);
        }
        k.compile(name);
    }
}

#[cfg(not(feature = "local"))]
fn build_tstt() {}
