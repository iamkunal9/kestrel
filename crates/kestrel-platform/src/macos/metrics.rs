//! Self-metrics via `proc_pid_rusage` (~30 LOC instead of the `sysinfo` crate; ADR-0014).

use crate::ProcessSample;
use std::time::{Duration, Instant};

#[repr(C)]
#[derive(Default)]
struct RusageInfoV0 {
    uuid: [u8; 16],
    user_time: u64,
    system_time: u64,
    pkg_idle_wkups: u64,
    interrupt_wkups: u64,
    pageins: u64,
    wired_size: u64,
    resident_size: u64,
    phys_footprint: u64,
    proc_start_abstime: u64,
    proc_exit_abstime: u64,
}

#[repr(C)]
#[derive(Default)]
struct MachTimebase {
    numer: u32,
    denom: u32,
}

unsafe extern "C" {
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut RusageInfoV0) -> i32;
    fn mach_timebase_info(info: *mut MachTimebase) -> i32;
}

const RUSAGE_INFO_V0: i32 = 0;

pub fn process_sample() -> ProcessSample {
    let mut r = RusageInfoV0::default();
    let mut tb = MachTimebase::default();
    // SAFETY: both calls only write into the structs we pass, which match the C layout.
    let ok = unsafe {
        mach_timebase_info(&mut tb);
        proc_pid_rusage(std::process::id() as i32, RUSAGE_INFO_V0, &mut r) == 0
    };
    let taken = Instant::now();
    if !ok || tb.denom == 0 {
        return ProcessSample {
            cpu_time: Duration::ZERO,
            footprint_bytes: 0,
            taken,
        };
    }
    // user/system times are in Mach absolute-time units.
    let ticks = (r.user_time + r.system_time) as u128;
    let nanos = ticks * tb.numer as u128 / tb.denom as u128;
    ProcessSample {
        cpu_time: Duration::from_nanos(nanos as u64),
        footprint_bytes: r.phys_footprint,
        taken,
    }
}
