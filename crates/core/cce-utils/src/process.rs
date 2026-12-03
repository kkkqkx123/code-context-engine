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
        return trimmed != 0;
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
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
