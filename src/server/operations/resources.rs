use std::time::{Duration, Instant};

pub(super) fn utilization(previous: &mut Option<(Instant, Duration)>, cpus: i32) -> Option<i32> {
    let now = Instant::now();
    let cpu = process_time()?;
    let (then, prior) = previous.replace((now, cpu))?;
    let elapsed = now.duration_since(then).as_nanos() * cpus as u128;
    Some(
        (cpu.checked_sub(prior)?.as_nanos() * 100)
            .checked_div(elapsed)?
            .min(100) as i32,
    )
}

#[cfg(target_os = "linux")]
fn process_time() -> Option<Duration> {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // The output pointer is valid for this synchronous clock read.
    (unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut ts) } == 0)
        .then(|| Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32))
}

#[cfg(windows)]
fn process_time() -> Option<Duration> {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentProcess, GetProcessTimes},
    };
    let (mut creation, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // The pseudo-handle needs no close. All four output FILETIMEs remain live through the call.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    (ok != 0).then(|| Duration::from_nanos((ticks(kernel) + ticks(user)).saturating_mul(100)))
}

#[cfg(not(any(target_os = "linux", windows)))]
fn process_time() -> Option<Duration> {
    None
}

pub(super) async fn resident_kib() -> Option<i64> {
    #[cfg(target_os = "linux")]
    {
        let status = tokio::fs::read_to_string("/proc/self/status").await.ok()?;
        status.lines().find_map(|line| {
            line.strip_prefix("VmRSS:")?
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::{
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::GetCurrentProcess,
        };
        let bytes = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: bytes,
            ..Default::default()
        };
        // Output buffer and byte count correspond to the same native structure.
        let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, bytes) };
        (ok != 0).then_some((counters.WorkingSetSize / 1024) as i64)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    None
}
