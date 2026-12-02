//! Process-level resource probes used by index stage reporting.

/// Current resident set size in KiB, read from the Linux process status file.
///
/// Returns `None` on platforms or containers where the file is unavailable.
/// Stage reports treat `None` as an unsampled value instead of guessing.
pub fn rss_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        let Some(value) = line.strip_prefix("VmRSS:") else {
            continue;
        };
        let kib = value.split_whitespace().next()?.parse::<u64>().ok()?;
        return Some(kib);
    }
    None
}

/// Ask the allocator to return freed pages to the OS (batch-gap reclamation).
///
/// Returns true when a trim was issued. Only the threshold check and the
/// counter live with the caller; this helper only performs the platform
/// call. On non-glibc targets (including macOS and musl) there is no
/// equivalent, so the call is a no-op returning false and behavior is
/// unchanged. Pure reclamation timing: no allocation semantics change.
pub fn trim_allocator_pages() -> bool {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: `malloc_trim` only advises the allocator to release free
        // memory at the top of the heap; it never moves live allocations
        // and is async-signal-safe to call from worker threads between
        // batches. Documented in `docs/archive/unsafe.md`.
        let trimmed = unsafe { libc::malloc_trim(0) };
        return trimmed != 0;
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}
