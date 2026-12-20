//! End-to-end check against the real disk (ADR-0072): crawl $HOME with the default
//! rules, write the index, reopen it, search. Prints counts and timings only, never file
//! names. Run with `cargo test --release -p kestrel-mod-launcher --test real_home -- --ignored --nocapture`.

use kestrel_mod_launcher::{Engine, Rules, SystemFs};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

#[test]
#[ignore]
fn crawl_index_and_search_home() {
    let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
    let dir = std::env::var_os("KESTREL_E2E_KEEP")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("kestrel-launcher-e2e-{}", std::process::id()))
        });
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("index.bin");

    let t = Instant::now();
    let engine = Engine::open_or_build(
        &file,
        vec![home.clone()],
        Rules::new(&home),
        SystemFs::default(),
    )
    .unwrap();
    let s = engine.stats();
    println!(
        "build: {:.2?}, {} entries, index {:.1} MB ({:.1} B/entry)",
        t.elapsed(),
        s.entries,
        s.file_bytes as f64 / 1e6,
        s.file_bytes as f64 / f64::from(s.entries.max(1))
    );
    drop(engine);

    let t = Instant::now();
    let engine = Engine::open_or_build(
        &file,
        vec![home.clone()],
        Rules::new(&home),
        SystemFs::default(),
    )
    .unwrap();
    println!("reopen (no crawl): {:.2?}", t.elapsed());

    let cancel = AtomicBool::new(false);
    for q in [
        "c", "do", "rea", "note", "pdf", "kest", "calc", "vsc", "safari", "zzqxj",
    ] {
        let _ = engine.search(q, 50, &cancel); // warm the page cache
        let t = Instant::now();
        let hits = engine.search(q, 50, &cancel);
        let apps = hits
            .iter()
            .filter(|h| matches!(h.kind, kestrel_mod_launcher::HitKind::App))
            .count();
        println!(
            "query {:>2} chars: {:>7.2?}  {:>2} hits ({apps} apps)",
            q.len(),
            t.elapsed(),
            hits.len()
        );
    }
    let fp = kestrel_platform::ProcessSample::now().footprint_bytes;
    println!(
        "process footprint after search: {:.1} MB",
        fp as f64 / 1048576.0
    );
    if std::env::var_os("KESTREL_E2E_KEEP").is_none() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// Footprint of the common case: an index already on disk is opened and searched
/// (no crawl in this process). Run `crawl_index_and_search_home` with
/// KESTREL_E2E_KEEP=<dir> first, then this with the same variable.
#[test]
#[ignore]
fn reopen_only_footprint() {
    let Some(dir) = std::env::var_os("KESTREL_E2E_KEEP") else {
        return;
    };
    let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
    let file = std::path::PathBuf::from(dir).join("index.bin");
    let before = kestrel_platform::ProcessSample::now().footprint_bytes;
    let engine = Engine::open_or_build(
        &file,
        vec![home.clone()],
        Rules::new(&home),
        SystemFs::default(),
    )
    .unwrap();
    let cancel = AtomicBool::new(false);
    for q in ["c", "do", "rea", "note", "pdf", "kest", "calc"] {
        let _ = engine.search(q, 50, &cancel);
    }
    let after = kestrel_platform::ProcessSample::now().footprint_bytes;
    println!(
        "reopen-only footprint: {:.1} MB before, {:.1} MB after open + 7 searches",
        before as f64 / 1048576.0,
        after as f64 / 1048576.0
    );
}
