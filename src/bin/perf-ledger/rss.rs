//! Process peak resident set size (RSS) probe (std-only) for the streaming
//! benchmark's memory ceiling. Native platforms report the kernel high-water
//! mark; other targets return `None` and the ceiling check is skipped.

#[cfg(target_os = "macos")]
mod imp {
    use std::os::raw::c_int;

    const RUSAGE_SELF: c_int = 0;

    #[repr(C)]
    struct Timeval {
        tv_sec: i64,
        tv_usec: i32,
    }

    /// Darwin `struct rusage` (`sys/resource.h`): two `timeval`s followed by
    /// fourteen `long` counters. `ru_maxrss` is the first counter and is
    /// reported in bytes on macOS.
    #[repr(C)]
    struct Rusage {
        ru_utime: Timeval,
        ru_stime: Timeval,
        ru_maxrss: i64,
        ru_ixrss: i64,
        ru_idrss: i64,
        ru_isrss: i64,
        ru_minflt: i64,
        ru_majflt: i64,
        ru_nswap: i64,
        ru_inblock: i64,
        ru_oublock: i64,
        ru_msgsnd: i64,
        ru_msgrcv: i64,
        ru_nsignals: i64,
        ru_nvcsw: i64,
        ru_nivcsw: i64,
    }

    extern "C" {
        fn getrusage(who: c_int, usage: *mut Rusage) -> c_int;
    }

    pub fn peak_rss_bytes() -> Option<u64> {
        // SAFETY: `Rusage` is a plain C struct with no invalid bit patterns;
        // `getrusage` fills it in place for RUSAGE_SELF.
        let mut usage: Rusage = unsafe { std::mem::zeroed() };
        let status = unsafe { getrusage(RUSAGE_SELF, &mut usage) };
        if status == 0 && usage.ru_maxrss > 0 {
            Some(usage.ru_maxrss as u64)
        } else {
            None
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    pub fn peak_rss_bytes() -> Option<u64> {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmHWM:") {
                let kilobytes: u64 = rest.split_whitespace().next()?.parse().ok()?;
                return Some(kilobytes.saturating_mul(1024));
            }
        }
        None
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod imp {
    pub fn peak_rss_bytes() -> Option<u64> {
        None
    }
}

/// Peak resident set size of this process in bytes, when the platform exposes
/// it without extra dependencies.
pub fn peak_rss_bytes() -> Option<u64> {
    imp::peak_rss_bytes()
}
