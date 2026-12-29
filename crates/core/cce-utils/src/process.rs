//! Process-level resource probes used by index stage reporting.

use std::sync::atomic::{AtomicU32, Ordering};

/// Maximum concurrency-reduction levels; each level halves concurrency.
pub const MAX_GOVERNOR_SHIFT: u32 = 32;

/// Current resident set size in KiB, read from the Linux process status file.
///
/// Returns `None` on platforms or containers where the file is unavailable.
/// Stage reports treat `None` as an unsampled value instead of guessing.
pub fn rss_kb() -> Option<u64> {
    proc_status_kb("VmRSS:")
}

/// Peak resident set size since process start in KiB (`VmHWM`).
///
/// Returns `None` on platforms or containers where the status file is
/// unavailable. Unlike stage watermarks sampled at batch gaps, this is the
/// kernel high-water mark and therefore captures intra-batch transients.
pub fn peak_rss_kb() -> Option<u64> {
    proc_status_kb("VmHWM:")
}

/// Anonymous (heap) resident set in KiB.
///
/// File-backed resident pages (mmap'd metadata database, local vector files,
/// ordinary page cache) are reclaimable by the kernel and must not drive
/// heap-pressure decisions. When the file-backed decomposition is
/// unavailable this falls back to total RSS, matching the decision rule used
/// by [`trim_allocator_if_rss_above`].
pub fn anon_rss_kb() -> Option<u64> {
    let rss = rss_kb()?;
    Some(match rss_file_kb() {
        Some(file) => rss.saturating_sub(file),
        None => rss,
    })
}

fn proc_status_kb(key: &str) -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(value) = line.strip_prefix(key) {
            return value.split_whitespace().next()?.parse::<u64>().ok();
        }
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
    /// Anonymous resident below both thresholds (or unsampled): nothing was
    /// reclaimed.
    None,
    /// Anonymous resident reached the conditional trim threshold and a trim
    /// was issued.
    Trimmed {
        /// Sampled total resident set in KiB at the check.
        rss_kb: u64,
        /// Sampled anonymous (heap) resident set in KiB used for the decision.
        heap_kb: u64,
    },
    /// Anonymous resident reached the governor ceiling: a trim was issued and
    /// the caller should additionally apply backpressure (for example,
    /// reduced concurrency for subsequent work). Takes precedence over
    /// `Trimmed`.
    Governor {
        /// Sampled total resident set in KiB at the check.
        rss_kb: u64,
        /// Sampled anonymous (heap) resident set in KiB used for the decision.
        heap_kb: u64,
    },
}

/// Sample resident memory once and reclaim allocator pages when a threshold
/// is met.
///
/// Thresholds are compared against the anonymous (heap) resident set:
/// file-backed pages (metadata mmap, vector mmap) are kernel-reclaimable and
/// must not trigger allocator trimming or backpressure. When the
/// file-backed decomposition is unavailable the total resident set is used
/// as the decision value.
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
    let heap = rss_file_kb()
        .map(|file| rss.saturating_sub(file))
        .unwrap_or(rss);
    if rss_ceiling_kb > 0 && heap >= rss_ceiling_kb {
        trim_allocator_pages();
        AllocatorTrimAction::Governor {
            rss_kb: rss,
            heap_kb: heap,
        }
    } else if arena_trim_rss_threshold_kb > 0
        && heap >= arena_trim_rss_threshold_kb
        && trim_allocator_pages()
    {
        AllocatorTrimAction::Trimmed {
            rss_kb: rss,
            heap_kb: heap,
        }
    } else {
        AllocatorTrimAction::None
    }
}

/// Process-wide concurrency reduction state driven by allocator trim actions.
///
/// The state is shared by every indexing run, hot-update parse batch and
/// long-lived task so heap pressure observed by one caller throttles the
/// others. Transitions: a governor hit escalates one level, a conditional
/// trim holds the level, and no pressure restores one level.
#[derive(Debug, Default)]
pub struct PressureGovernor {
    shift: AtomicU32,
}

impl PressureGovernor {
    /// Create a governor at the unreduced level.
    pub const fn new() -> Self {
        Self {
            shift: AtomicU32::new(0),
        }
    }

    /// Apply one gap action and return the resulting reduction level.
    pub fn apply(&self, action: AllocatorTrimAction) -> u32 {
        let mut current = self.shift.load(Ordering::Relaxed);
        loop {
            let next = match action {
                AllocatorTrimAction::Governor { .. } => {
                    current.saturating_add(1).min(MAX_GOVERNOR_SHIFT)
                }
                AllocatorTrimAction::Trimmed { .. } => current,
                AllocatorTrimAction::None => current.saturating_sub(1),
            };
            match self.shift.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return next,
                Err(observed) => current = observed,
            }
        }
    }

    /// Current reduction level.
    pub fn level(&self) -> u32 {
        self.shift.load(Ordering::Relaxed)
    }

    /// Effective concurrency for `base` under the current reduction level,
    /// halving per level with a floor of one. Uses checked shifting so a
    /// level at or beyond the pointer width cannot overflow.
    pub fn scale_concurrency(&self, base: usize) -> usize {
        let level = self.level().min(MAX_GOVERNOR_SHIFT);
        base.checked_shr(level).unwrap_or(0).max(1)
    }

    /// Reset the reduction level to zero.
    pub fn reset(&self) {
        self.shift.store(0, Ordering::Release);
    }
}

/// Process-wide pressure governor shared by all indexing work.
pub static PROCESS_PRESSURE_GOVERNOR: PressureGovernor = PressureGovernor::new();

/// Apply one gap action to the process-wide governor and return the level.
pub fn apply_pressure_action(action: AllocatorTrimAction) -> u32 {
    PROCESS_PRESSURE_GOVERNOR.apply(action)
}

/// Current process-wide concurrency reduction level.
pub fn pressure_shift_level() -> u32 {
    PROCESS_PRESSURE_GOVERNOR.level()
}

/// Scale a base concurrency by the process-wide pressure level.
pub fn scale_concurrency_by_pressure(base: usize) -> usize {
    PROCESS_PRESSURE_GOVERNOR.scale_concurrency(base)
}

/// Free bytes available to unprivileged callers on the filesystem holding
/// `path`, via `statvfs`. Used by benchmark pre-flight checks to fail fast
/// instead of running out of scratch space mid-run. Returns an error when
/// the filesystem cannot be queried or the platform has no equivalent.
pub fn filesystem_available_bytes(path: &std::path::Path) -> std::io::Result<u64> {
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let raw = CString::new(path.as_os_str().as_bytes()).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "path contains NUL")
        })?;
        // Documented in `docs/archive/unsafe.md`: libc carries no invariants
        // the compiler can check, so the call is audited by reading.
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        let result = unsafe { libc::statvfs(raw.as_ptr(), &mut stat) };
        if result != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(stat.f_bavail * stat.f_frsize)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "filesystem availability probe is only available on Linux",
        ))
    }
}

/// Total physical memory in bytes from `/proc/meminfo`.
///
/// Returns `None` off Linux or when the rollup is unavailable; callers
/// skip the check instead of guessing.
pub fn mem_total_bytes() -> Option<u64> {
    meminfo_kib("MemTotal:").map(|kib| kib * 1024)
}

/// Memory available to new allocations in bytes from `/proc/meminfo`.
///
/// Same availability contract as [`mem_total_bytes`]: `None` means the
/// check is skipped, never that memory is zero.
pub fn mem_available_bytes() -> Option<u64> {
    meminfo_kib("MemAvailable:").map(|kib| kib * 1024)
}

/// Effective memory limit for this process in bytes.
///
/// The smaller of host physical memory (`MemTotal`) and any container
/// cgroup limit visible to the process. Returns `None` when neither source
/// is readable (non-Linux or stripped `/proc`); callers skip host-derived
/// defaults instead of guessing.
pub fn memory_limit_bytes() -> Option<u64> {
    let host = mem_total_bytes();
    let cgroup = cgroup_limit_bytes();
    match (host, cgroup) {
        (Some(host), Some(cgroup)) => Some(host.min(cgroup)),
        (Some(host), None) => Some(host),
        (None, Some(cgroup)) => Some(cgroup),
        (None, None) => None,
    }
}

fn meminfo_kib(key: &str) -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    for line in info.lines() {
        if let Some(value) = line.strip_prefix(key) {
            return value.split_whitespace().next()?.parse::<u64>().ok();
        }
    }
    None
}

fn cgroup_limit_bytes() -> Option<u64> {
    cgroup_limit_from(
        std::path::Path::new("/sys/fs/cgroup"),
        std::path::Path::new("/proc/self/cgroup"),
    )
}

/// Resolve the visible cgroup memory limit from a sysfs root and a
/// `/proc/self/cgroup` snapshot.
///
/// Both cgroup v2 (`memory.max`) and v1 (`memory.limit_in_bytes`) are
/// considered. The process's own cgroup path and every ancestor up to the
/// root contribute their limit; the smallest valid value wins. Unlimited
/// markers (`max` and the near-`u64` v1 sentinel) are ignored.
fn cgroup_limit_from(sys_root: &std::path::Path, self_cgroup: &std::path::Path) -> Option<u64> {
    let mut limits = Vec::new();
    if let Some(limit) = read_cgroup_limit_file(&sys_root.join("memory.max")) {
        limits.push(limit);
    }
    if let Some(limit) =
        read_cgroup_limit_file(&sys_root.join("memory").join("memory.limit_in_bytes"))
    {
        limits.push(limit);
    }
    if let Ok(raw) = std::fs::read_to_string(self_cgroup) {
        for line in raw.lines() {
            let mut parts = line.splitn(3, ':');
            let (Some(hierarchy), Some(controllers), Some(rel_path)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if hierarchy == "0" && controllers.is_empty() {
                collect_ancestor_limits(sys_root, rel_path, "memory.max", &mut limits);
            } else if controllers.split(',').any(|name| name == "memory") {
                let v1_root = sys_root.join("memory");
                collect_ancestor_limits(&v1_root, rel_path, "memory.limit_in_bytes", &mut limits);
            }
        }
    }
    limits.into_iter().min()
}

fn collect_ancestor_limits(
    base: &std::path::Path,
    rel_path: &str,
    file_name: &str,
    limits: &mut Vec<u64>,
) {
    let mut current = rel_path.trim_matches('/').to_string();
    loop {
        let dir = if current.is_empty() {
            base.to_path_buf()
        } else {
            base.join(&current)
        };
        if let Some(limit) = read_cgroup_limit_file(&dir.join(file_name)) {
            limits.push(limit);
        }
        if current.is_empty() {
            break;
        }
        match current.rfind('/') {
            Some(index) => current.truncate(index),
            None => current.clear(),
        }
    }
}

fn read_cgroup_limit_file(path: &std::path::Path) -> Option<u64> {
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("max") {
        return None;
    }
    let bytes = trimmed.parse::<u64>().ok()?;
    // cgroup v1 reports a near-u64 ceiling for "unlimited"; anything at or
    // above 2^60 cannot be a real container limit.
    (bytes > 0 && bytes < (1u64 << 60)).then_some(bytes)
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
    fn anonymous_resident_does_not_exceed_total() {
        let (rss, anon) = match (rss_kb(), anon_rss_kb()) {
            (Some(rss), Some(anon)) => (rss, anon),
            _ => return,
        };
        assert!(
            anon <= rss,
            "anonymous {anon} KiB exceeds resident {rss} KiB"
        );
    }

    #[test]
    fn peak_resident_covers_current_resident() {
        let (rss, peak) = match (rss_kb(), peak_rss_kb()) {
            (Some(rss), Some(peak)) => (rss, peak),
            _ => return,
        };
        assert!(peak >= rss, "peak {peak} KiB is below resident {rss} KiB");
    }

    #[test]
    fn pressure_governor_escalates_holds_and_recovers() {
        let governor = PressureGovernor::new();
        let hit = AllocatorTrimAction::Governor {
            rss_kb: 100,
            heap_kb: 100,
        };
        let trimmed = AllocatorTrimAction::Trimmed {
            rss_kb: 100,
            heap_kb: 100,
        };
        assert_eq!(governor.apply(hit), 1);
        assert_eq!(governor.apply(hit), 2);
        // Between the thresholds the current level is held.
        assert_eq!(governor.apply(trimmed), 2);
        // Pressure cleared: recover one level per observation.
        assert_eq!(governor.apply(AllocatorTrimAction::None), 1);
        assert_eq!(governor.apply(AllocatorTrimAction::None), 0);
        assert_eq!(governor.apply(AllocatorTrimAction::None), 0);
    }

    #[test]
    fn pressure_governor_saturates_and_scales_safely() {
        let governor = PressureGovernor::new();
        let hit = AllocatorTrimAction::Governor {
            rss_kb: 0,
            heap_kb: 0,
        };
        for _ in 0..(MAX_GOVERNOR_SHIFT + 8) {
            governor.apply(hit);
        }
        assert_eq!(governor.level(), MAX_GOVERNOR_SHIFT);
        // Even at the saturation level the concurrency floor stays one.
        assert_eq!(governor.scale_concurrency(16), 1);
        governor.reset();
        assert_eq!(governor.level(), 0);
        assert_eq!(governor.scale_concurrency(16), 16);
        assert_eq!(governor.scale_concurrency(0), 1);
    }

    #[test]
    fn memory_limit_does_not_exceed_host_total() {
        let (limit, host) = match (memory_limit_bytes(), mem_total_bytes()) {
            (Some(limit), Some(host)) => (limit, host),
            _ => return,
        };
        assert!(
            limit <= host,
            "effective limit {limit} exceeds host total {host}"
        );
    }

    #[test]
    fn cgroup_limit_uses_minimum_ancestor() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("a/b")).expect("create cgroup dirs");
        std::fs::write(root.join("memory.max"), "max\n").expect("write root limit");
        std::fs::write(root.join("a/memory.max"), "1073741824\n").expect("write parent limit");
        std::fs::write(root.join("a/b/memory.max"), "536870912\n").expect("write leaf limit");
        let self_cgroup = root.join("self_cgroup");
        std::fs::write(&self_cgroup, "0::/a/b\n").expect("write self cgroup");
        assert_eq!(cgroup_limit_from(root, &self_cgroup), Some(536_870_912));
    }

    #[test]
    fn cgroup_unlimited_markers_are_ignored() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("memory")).expect("create cgroup dirs");
        std::fs::write(root.join("memory.max"), "max\n").expect("write v2 root limit");
        std::fs::write(
            root.join("memory/memory.limit_in_bytes"),
            "9223372036854771712\n",
        )
        .expect("write v1 sentinel limit");
        let self_cgroup = root.join("self_cgroup");
        std::fs::write(&self_cgroup, "4:memory:/\n").expect("write self cgroup");
        assert_eq!(cgroup_limit_from(root, &self_cgroup), None);
    }

    #[test]
    fn cgroup_v1_limit_is_resolved() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("memory/docker/abc")).expect("create cgroup dirs");
        std::fs::write(
            root.join("memory/docker/abc/memory.limit_in_bytes"),
            "268435456\n",
        )
        .expect("write v1 limit");
        let self_cgroup = root.join("self_cgroup");
        std::fs::write(&self_cgroup, "4:memory:/docker/abc\n").expect("write self cgroup");
        assert_eq!(cgroup_limit_from(root, &self_cgroup), Some(268_435_456));
    }
}
