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

/// Anonymous (heap) resident memory in KiB, excluding file-backed page cache.
///
/// Total RSS includes memory-mapped files such as the metadata database and
/// local vector segments; those pages are reclaimable by the kernel and must
/// not drive heap-pressure decisions. When the file-backed component cannot
/// be sampled, falls back to total RSS so the value stays a conservative
/// upper bound. Returns `None` where RSS itself is unavailable.
pub fn rss_anon_kb() -> Option<u64> {
    let rss = rss_kb()?;
    Some(rss.saturating_sub(rss_file_kb().unwrap_or(0)))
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
    /// Anonymous RSS reached the conditional trim threshold and a trim was
    /// issued.
    Trimmed {
        /// Sampled anonymous resident set in KiB at the check.
        anon_rss_kb: u64,
    },
    /// Anonymous RSS reached the governor ceiling: a trim was issued and the
    /// caller should additionally apply backpressure (for example, reduced
    /// concurrency for subsequent work). Takes precedence over `Trimmed`.
    Governor {
        /// Sampled anonymous resident set in KiB at the check.
        anon_rss_kb: u64,
    },
}

/// Sample anonymous RSS once and reclaim allocator pages when a threshold is
/// met.
///
/// Thresholds are compared against anonymous (heap) RSS so reclaimable
/// file-backed pages do not trigger heap-pressure actions. At most one trim
/// is issued per call. A threshold of 0 disables that tier. This is the
/// single implementation of the batch-gap policy shared by the full-index
/// pipeline, its finalize stages, and hot updates: reclamation and accounting
/// only, never data eviction.
pub fn trim_allocator_if_rss_above(
    rss_ceiling_kb: u64,
    arena_trim_rss_threshold_kb: u64,
) -> AllocatorTrimAction {
    let Some(rss) = rss_anon_kb() else {
        return AllocatorTrimAction::None;
    };
    if rss_ceiling_kb > 0 && rss >= rss_ceiling_kb {
        trim_allocator_pages();
        AllocatorTrimAction::Governor { anon_rss_kb: rss }
    } else if arena_trim_rss_threshold_kb > 0
        && rss >= arena_trim_rss_threshold_kb
        && trim_allocator_pages()
    {
        AllocatorTrimAction::Trimmed { anon_rss_kb: rss }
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

/// Effective total memory visible to this process, in bytes.
///
/// On Linux this is the smaller of host physical memory (`MemTotal`) and the
/// cgroup memory limit, so containerised deployments derive thresholds from
/// the container quota instead of the host size. Returns `None` off Linux or
/// when neither source is available; callers skip the check instead of
/// guessing.
pub fn mem_total_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let host = meminfo_kib("MemTotal:").map(|kib| kib * 1024);
        min_known(host, cgroup_memory_limit_bytes())
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Memory currently available to new allocations, in bytes.
///
/// On Linux this is the smaller of host `MemAvailable` and the remaining
/// cgroup quota (limit minus current usage). A missing component falls back
/// to the other; `None` means neither is available and the check is skipped,
/// never that memory is zero.
pub fn mem_available_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let host = meminfo_kib("MemAvailable:").map(|kib| kib * 1024);
        let cgroup = match (cgroup_memory_limit_bytes(), cgroup_memory_usage_bytes()) {
            (Some(limit), Some(used)) => Some(limit.saturating_sub(used)),
            _ => None,
        };
        min_known(host, cgroup)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn min_known(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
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

/// Cgroup memory limit in bytes, or `None` when unlimited/unavailable.
///
/// Reads cgroup v2 (`memory.max`) first, then cgroup v1
/// (`memory.limit_in_bytes`). The path is resolved from `/proc/self/cgroup`
/// so a non-root cgroup directory is honoured; the mount root is used as a
/// fallback for namespace-confined processes.
pub fn cgroup_memory_limit_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        if let Some(raw) = read_cgroup_v2_file("memory.max") {
            return parse_cgroup_limit(&raw);
        }
        if let Some(raw) = read_cgroup_v1_file("memory", "memory.limit_in_bytes") {
            return parse_cgroup_limit(&raw);
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Current cgroup memory usage in bytes, or `None` when unavailable.
///
/// Mirrors [`cgroup_memory_limit_bytes`]: cgroup v2 `memory.current` first,
/// then cgroup v1 `memory.usage_in_bytes`.
pub fn cgroup_memory_usage_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        if let Some(raw) = read_cgroup_v2_file("memory.current") {
            return raw.trim().parse::<u64>().ok();
        }
        if let Some(raw) = read_cgroup_v1_file("memory", "memory.usage_in_bytes") {
            return raw.trim().parse::<u64>().ok();
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Parse a cgroup memory limit value.
///
/// `"max"`, zero, oversized v1 unlimited sentinels and non-numeric values all
/// map to `None` so callers treat them as "no limit".
#[cfg(target_os = "linux")]
fn parse_cgroup_limit(raw: &str) -> Option<u64> {
    const CGROUP_V1_UNLIMITED_SENTINEL: u64 = 1 << 60;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "max" {
        return None;
    }
    let value = trimmed.parse::<u64>().ok()?;
    if value == 0 || value >= CGROUP_V1_UNLIMITED_SENTINEL {
        return None;
    }
    Some(value)
}

#[cfg(target_os = "linux")]
fn cgroup_self_path(controller: &str) -> Option<String> {
    let raw = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    for line in raw.lines() {
        let mut parts = line.splitn(3, ':');
        let _hierarchy = parts.next()?;
        let controllers = parts.next()?;
        let path = parts.next()?;
        let matched = if controller.is_empty() {
            controllers.is_empty()
        } else {
            controllers.split(',').any(|item| item == controller)
        };
        if matched && path.starts_with('/') {
            return Some(path.to_string());
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn read_cgroup_v2_file(name: &str) -> Option<String> {
    let mut candidates = Vec::new();
    if let Some(path) = cgroup_self_path("") {
        candidates.push(
            std::path::PathBuf::from("/sys/fs/cgroup")
                .join(path.trim_start_matches('/'))
                .join(name),
        );
    }
    candidates.push(std::path::PathBuf::from("/sys/fs/cgroup").join(name));
    candidates
        .into_iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
}

#[cfg(target_os = "linux")]
fn read_cgroup_v1_file(controller: &str, name: &str) -> Option<String> {
    let mut candidates = Vec::new();
    if let Some(path) = cgroup_self_path(controller) {
        candidates.push(
            std::path::PathBuf::from("/sys/fs/cgroup")
                .join(controller)
                .join(path.trim_start_matches('/'))
                .join(name),
        );
    }
    candidates.push(
        std::path::PathBuf::from("/sys/fs/cgroup")
            .join(controller)
            .join(name),
    );
    candidates
        .into_iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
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

    #[test]
    fn anonymous_rss_does_not_exceed_resident() {
        let (rss, anon) = match (rss_kb(), rss_anon_kb()) {
            (Some(rss), Some(anon)) => (rss, anon),
            _ => return,
        };
        assert!(
            anon <= rss,
            "anonymous {anon} KiB exceeds resident {rss} KiB"
        );
    }

    #[test]
    fn min_known_prefers_available_components() {
        assert_eq!(min_known(Some(10), Some(4)), Some(4));
        assert_eq!(min_known(Some(10), None), Some(10));
        assert_eq!(min_known(None, Some(7)), Some(7));
        assert_eq!(min_known(None, None), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cgroup_limit_parsing_rejects_unlimited_values() {
        assert_eq!(parse_cgroup_limit("max\n"), None);
        assert_eq!(parse_cgroup_limit("0\n"), None);
        assert_eq!(parse_cgroup_limit("9223372036854771712\n"), None);
        assert_eq!(parse_cgroup_limit(""), None);
        assert_eq!(parse_cgroup_limit("not-a-number\n"), None);
        assert_eq!(parse_cgroup_limit("1073741824\n"), Some(1073741824));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cgroup_limit_does_not_exceed_host_total() {
        let host = meminfo_kib("MemTotal:").map(|kib| kib * 1024);
        let total = mem_total_bytes();
        if let (Some(host), Some(total)) = (host, total) {
            assert!(
                total <= host,
                "effective total {total} exceeds host total {host}"
            );
        }
    }
}
