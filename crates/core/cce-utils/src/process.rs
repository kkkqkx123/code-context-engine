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

/// File-backed resident pages in KiB, summed from the process rollup.
///
/// This is the page-cache component of RSS (mapped files such as the
/// metadata database and memory-mapped index segments). The heap
/// component is total RSS minus this value. Prefers the `RssFile` line
/// where the kernel provides it; older rollups only carry `Rss` and
/// `Anonymous`, in which case file-backed pages are estimated as
/// `Rss - Anonymous - ShmemPmdMapped - hugetlb`, the same decomposition
/// `smem` uses. Returns `None` where the rollup is unavailable; stage
/// reports treat `None` as unsampled.
pub fn rss_file_kb() -> Option<u64> {
    let rollup = std::fs::read_to_string("/proc/self/smaps_rollup").ok()?;
    let mut file_total = 0u64;
    let mut file_found = false;
    let mut rss_total = 0u64;
    let mut sub_total = 0u64;
    for line in rollup.lines() {
        if let Some(value) = line.strip_prefix("RssFile:") {
            let kib = value.split_whitespace().next()?.parse::<u64>().ok()?;
            file_total = file_total.saturating_add(kib);
            file_found = true;
            continue;
        }
        if let Some(value) = line.strip_prefix("Rss:") {
            let kib = value.split_whitespace().next()?.parse::<u64>().ok()?;
            rss_total = rss_total.saturating_add(kib);
            continue;
        }
        let sub = line
            .strip_prefix("Anonymous:")
            .or_else(|| line.strip_prefix("ShmemPmdMapped:"))
            .or_else(|| line.strip_prefix("Shared_Hugetlb:"))
            .or_else(|| line.strip_prefix("Private_Hugetlb:"));
        if let Some(value) = sub {
            let kib = value.split_whitespace().next()?.parse::<u64>().ok()?;
            sub_total = sub_total.saturating_add(kib);
        }
    }
    if file_found {
        return Some(file_total);
    }
    (rss_total > 0).then(|| rss_total.saturating_sub(sub_total))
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
        trimmed != 0
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Outcome of one conditional allocator-reclamation check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocatorTrimAction {
    /// RSS below both thresholds (or unsampled): nothing was reclaimed.
    None,
    /// RSS reached the conditional trim threshold and a trim was issued.
    Trimmed {
        /// Sampled resident set in KiB at the check.
        rss_kb: u64,
    },
    /// RSS reached the governor ceiling: a trim was issued and the caller
    /// should additionally apply backpressure (for example, reduced
    /// concurrency for subsequent work). Takes precedence over `Trimmed`.
    Governor {
        /// Sampled resident set in KiB at the check.
        rss_kb: u64,
    },
}

/// Sample RSS once and reclaim allocator pages when a threshold is met.
///
/// At most one trim is issued per call. A threshold of 0 disables that
/// tier. This is the single implementation of the batch-gap policy shared
/// by the full-index pipeline, its finalize stages, and hot updates:
/// reclamation and accounting only, never data eviction.
pub fn trim_allocator_if_rss_above(
    rss_ceiling_kb: u64,
    arena_trim_rss_threshold_kb: u64,
) -> AllocatorTrimAction {
    let Some(rss) = rss_kb() else {
        return AllocatorTrimAction::None;
    };
    if rss_ceiling_kb > 0 && rss >= rss_ceiling_kb {
        trim_allocator_pages();
        AllocatorTrimAction::Governor { rss_kb: rss }
    } else if arena_trim_rss_threshold_kb > 0
        && rss >= arena_trim_rss_threshold_kb
        && trim_allocator_pages()
    {
        AllocatorTrimAction::Trimmed { rss_kb: rss }
    } else {
        AllocatorTrimAction::None
    }
}

/// Free bytes available to unprivileged callers on the filesystem holding
/// `path`, via `statvfs`. Used by benchmark pre-flight checks to fail fast
/// instead of running out of scratch space mid-run. Returns an error when
/// the filesystem cannot be queried.
#[cfg(target_os = "linux")]
pub fn filesystem_available_bytes(path: &std::path::Path) -> std::io::Result<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let raw = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "path contains NUL"))?;
    // Documented in `docs/archive/unsafe.md`: libc carries no invariants
    // the compiler can check, so the call is audited by reading.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let result = unsafe { libc::statvfs(raw.as_ptr(), &mut stat) };
    if result != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(stat.f_bavail * stat.f_frsize)
}

/// Total physical memory in bytes from `/proc/meminfo`.
///
/// Returns `None` off Linux or when the rollup is unavailable; callers
/// skip the check instead of guessing.
#[cfg(target_os = "linux")]
pub fn mem_total_bytes() -> Option<u64> {
    meminfo_kib("MemTotal:").map(|kib| kib * 1024)
}

/// Memory available to new allocations in bytes from `/proc/meminfo`.
///
/// Same availability contract as [`mem_total_bytes`]: `None` means the
/// check is skipped, never that memory is zero.
#[cfg(target_os = "linux")]
pub fn mem_available_bytes() -> Option<u64> {
    meminfo_kib("MemAvailable:").map(|kib| kib * 1024)
}

#[cfg(target_os = "linux")]
fn meminfo_kib(key: &str) -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    for line in info.lines() {
        if let Some(value) = line.strip_prefix(key) {
            return value.split_whitespace().next()?.parse::<u64>().ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// File-backed pages are a component of RSS: on platforms without
    /// the measurement the probes stay silent instead of guessing.
    #[test]
    fn file_backed_does_not_exceed_resident() {
        let (rss, file) = match (rss_kb(), rss_file_kb()) {
            (Some(rss), Some(file)) => (rss, file),
            _ => return,
        };
        assert!(
            file <= rss,
            "file-backed {file} KiB exceeds resident {rss} KiB"
        );
    }
}
