//! Open the default mic for 1.5 s through `voice::AudioInput` and report the format,
//! time to first buffer and level, then drop it (dev check for ADR-0032/0034). Does
//! nothing unless Microphone access is already granted, so it never prompts.
//!   cargo run -p kestrel-platform --features voice --example mic_probe

#[cfg(feature = "voice")]
fn main() {
    use kestrel_platform::{Permission, PermissionState, permissions, voice::AudioInput};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    let state = permissions::check(Permission::Microphone);
    if state != PermissionState::Granted {
        println!("microphone permission: {state:?}; not opening the mic");
        return;
    }
    let stats = Arc::new(Mutex::new((None::<Duration>, 0usize, 0f64)));
    let sink = stats.clone();
    let t = Instant::now();
    let (input, fmt) = AudioInput::start(Box::new(move |data, _| {
        let mut s = sink.lock().unwrap();
        s.0.get_or_insert(t.elapsed());
        s.1 += data.len();
        s.2 += data.iter().map(|x| f64::from(x * x)).sum::<f64>();
    }))
    .expect("start");
    println!("opened in {:.0?}: {fmt:?}", t.elapsed());
    std::thread::sleep(Duration::from_millis(1500));
    drop(input);
    let s = stats.lock().unwrap();
    let rms = (s.2 / s.1.max(1) as f64).sqrt();
    println!(
        "first buffer after {:?}; {} samples; rms {rms:.4}",
        s.0, s.1
    );
}

#[cfg(not(feature = "voice"))]
fn main() {}
