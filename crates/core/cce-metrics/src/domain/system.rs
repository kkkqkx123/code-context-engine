//! System resource metrics
//!
//! This module provides metrics for monitoring system resources,
//! including CPU usage, memory consumption, swap utilization,
//! per-process disk I/O (Linux), and system-wide network I/O.

use crate::{LabeledFloatGauge, LabeledGauge, MetricsRegistry};
use std::sync::Arc;
use sysinfo::{Networks, System};
use tracing::debug;

/// System resource metrics collector
pub struct SystemMetrics {
    registry: Arc<MetricsRegistry>,
    system: Arc<parking_lot::Mutex<System>>,
    networks: Arc<parking_lot::Mutex<Networks>>,

    cpu_usage_percent: LabeledFloatGauge,

    memory_used_bytes: LabeledGauge,
    memory_total_bytes: LabeledGauge,
    memory_limit_bytes: LabeledGauge,
    memory_usage_percent: LabeledFloatGauge,

    swap_used_bytes: LabeledGauge,
    swap_total_bytes: LabeledGauge,

    disk_read_bytes: LabeledGauge,
    disk_write_bytes: LabeledGauge,

    process_rss_bytes: LabeledGauge,
    process_anon_rss_bytes: LabeledGauge,
    process_file_rss_bytes: LabeledGauge,
    process_cpu_usage_percent: LabeledFloatGauge,
    process_open_fds: LabeledGauge,

    net_recv_bytes: LabeledGauge,
    net_sent_bytes: LabeledGauge,
}

impl SystemMetrics {
    pub fn new(registry: &Arc<MetricsRegistry>) -> Self {
        let mut system = System::new_all();
        system.refresh_all();

        Self {
            registry: registry.clone(),
            system: Arc::new(parking_lot::Mutex::new(system)),
            networks: Arc::new(parking_lot::Mutex::new(Networks::new_with_refreshed_list())),

            cpu_usage_percent: registry.float_gauge("system_cpu_usage_percent", &[]),

            memory_used_bytes: registry.gauge("system_memory_used_bytes", &[]),
            memory_total_bytes: registry.gauge("system_memory_total_bytes", &[]),
            memory_limit_bytes: registry.gauge("system_memory_limit_bytes", &[]),
            memory_usage_percent: registry.float_gauge("system_memory_usage_percent", &[]),

            swap_used_bytes: registry.gauge("system_swap_used_bytes", &[]),
            swap_total_bytes: registry.gauge("system_swap_total_bytes", &[]),

            disk_read_bytes: registry.gauge("system_disk_read_bytes", &[]),
            disk_write_bytes: registry.gauge("system_disk_write_bytes", &[]),

            process_rss_bytes: registry.gauge("process_rss_bytes", &[]),
            process_anon_rss_bytes: registry.gauge("process_anon_rss_bytes", &[]),
            process_file_rss_bytes: registry.gauge("process_file_rss_bytes", &[]),
            process_cpu_usage_percent: registry.float_gauge("process_cpu_usage_percent", &[]),
            process_open_fds: registry.gauge("process_open_fds", &[]),

            net_recv_bytes: registry.gauge("system_net_recv_bytes", &[]),
            net_sent_bytes: registry.gauge("system_net_sent_bytes", &[]),
        }
    }

    pub fn collect(&self) {
        self.collect_cpu_memory_swap();
        self.collect_network();
        self.collect_process();
        #[cfg(target_os = "linux")]
        self.collect_disk_io();
    }

    /// Collect this server process's own resource usage (RSS, CPU, open FDs).
    fn collect_process(&self) {
        use sysinfo::ProcessesToUpdate;

        let pid = sysinfo::Pid::from_u32(std::process::id());
        let mut system = self.system.lock();
        system.refresh_processes(ProcessesToUpdate::Some(&[pid]), false);

        if let Some(proc_info) = system.process(pid) {
            self.process_rss_bytes.set(proc_info.memory());
            self.process_cpu_usage_percent
                .set(proc_info.cpu_usage() as f64);
        } else {
            debug!("Failed to collect own process info from sysinfo");
        }

        // Split the resident set into anonymous (heap) and file-backed
        // (mmap/page cache) components so dashboard readers can tell
        // reclaimable pages from heap pressure.
        if let Some(anon_kb) = cce_utils::anon_rss_kb() {
            self.process_anon_rss_bytes
                .set(anon_kb.saturating_mul(1024));
        }
        if let Some(file_kb) = cce_utils::rss_file_kb() {
            self.process_file_rss_bytes
                .set(file_kb.saturating_mul(1024));
        }

        #[cfg(target_os = "linux")]
        {
            use procfs::process::Process;

            match Process::myself().and_then(|p| p.fd_count()) {
                Ok(fd_count) => self.process_open_fds.set(fd_count as u64),
                Err(e) => debug!(error = %e, "Failed to collect process open FD count"),
            }
        }
    }

    fn collect_cpu_memory_swap(&self) {
        let mut system = self.system.lock();

        system.refresh_cpu_usage();
        system.refresh_memory();

        let cpu_usage = system.global_cpu_usage();
        self.cpu_usage_percent.set(cpu_usage as f64);

        let memory_used = system.used_memory();
        let memory_total = system.total_memory();
        let memory_percent = if memory_total > 0 {
            (memory_used as f64 / memory_total as f64) * 100.0
        } else {
            0.0
        };

        self.memory_used_bytes.set(memory_used);
        self.memory_total_bytes.set(memory_total);
        self.memory_limit_bytes
            .set(cce_utils::memory_limit_bytes().unwrap_or(memory_total));
        self.memory_usage_percent.set(memory_percent);

        let swap_used = system.used_swap();
        let swap_total = system.total_swap();
        self.swap_used_bytes.set(swap_used);
        self.swap_total_bytes.set(swap_total);

        debug!(
            cpu_usage = cpu_usage,
            memory_percent = memory_percent,
            "Collected system metrics"
        );
    }

    fn collect_network(&self) {
        let mut networks = self.networks.lock();

        networks.refresh(true);

        let (total_recv, total_sent) =
            networks
                .iter()
                .fold((0u64, 0u64), |(acc_recv, acc_sent), (_name, data)| {
                    (
                        acc_recv.saturating_add(data.total_received()),
                        acc_sent.saturating_add(data.total_transmitted()),
                    )
                });

        self.net_recv_bytes.set(total_recv);
        self.net_sent_bytes.set(total_sent);

        debug!(
            recv_bytes = total_recv,
            sent_bytes = total_sent,
            "Collected network I/O metrics"
        );
    }

    #[cfg(target_os = "linux")]
    fn collect_disk_io(&self) {
        use procfs::process::Process;

        match Process::myself().and_then(|p| p.io()) {
            Ok(io) => {
                self.disk_read_bytes.set(io.read_bytes);
                self.disk_write_bytes.set(io.write_bytes);
                debug!(
                    read_bytes = io.read_bytes,
                    write_bytes = io.write_bytes,
                    "Collected per-process disk I/O"
                );
            }
            Err(e) => {
                debug!(error = %e, "Failed to collect per-process disk I/O");
            }
        }
    }

    pub fn get_health_summary(&self) -> SystemHealthSummary {
        let system = self.system.lock();

        let memory_used = system.used_memory();
        let memory_total = system.total_memory();
        let memory_percent = if memory_total > 0 {
            (memory_used as f64 / memory_total as f64) * 100.0
        } else {
            0.0
        };

        SystemHealthSummary {
            cpu_usage_percent: system.global_cpu_usage() as f64,
            memory_used_bytes: memory_used,
            memory_total_bytes: memory_total,
            memory_limit_bytes: self.memory_limit_bytes.get(),
            memory_usage_percent: memory_percent,
            swap_used_bytes: system.used_swap(),
            swap_total_bytes: system.total_swap(),
            disk_read_bytes: self.disk_read_bytes.get(),
            disk_write_bytes: self.disk_write_bytes.get(),
            net_recv_bytes: self.net_recv_bytes.get(),
            net_sent_bytes: self.net_sent_bytes.get(),
            process_rss_bytes: self.process_rss_bytes.get(),
            process_anon_rss_bytes: self.process_anon_rss_bytes.get(),
            process_file_rss_bytes: self.process_file_rss_bytes.get(),
            process_open_fds: self.process_open_fds.get(),
        }
    }

    pub fn registry(&self) -> &Arc<MetricsRegistry> {
        &self.registry
    }
}

/// System health summary for API responses
#[derive(Debug, Clone, serde::Serialize)]
pub struct SystemHealthSummary {
    pub cpu_usage_percent: f64,
    pub memory_used_bytes: u64,
    pub memory_total_bytes: u64,
    /// Effective memory limit (host total or container cgroup, whichever is
    /// smaller); falls back to host total when no limit can be read.
    pub memory_limit_bytes: u64,
    pub memory_usage_percent: f64,
    pub swap_used_bytes: u64,
    pub swap_total_bytes: u64,
    pub disk_read_bytes: u64,
    pub disk_write_bytes: u64,
    pub net_recv_bytes: u64,
    pub net_sent_bytes: u64,
    pub process_rss_bytes: u64,
    pub process_anon_rss_bytes: u64,
    pub process_file_rss_bytes: u64,
    pub process_open_fds: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MetricsRegistry;

    #[tokio::test]
    async fn test_system_metrics_creation() {
        let registry = Arc::new(MetricsRegistry::new());
        let _metrics = SystemMetrics::new(&registry);
    }

    #[tokio::test]
    async fn test_system_metrics_collection() {
        let registry = Arc::new(MetricsRegistry::new());
        let metrics = SystemMetrics::new(&registry);

        metrics.collect();

        let snapshot = registry.export_all();
        let has_float_gauge = snapshot
            .metrics
            .iter()
            .any(|m| matches!(m.value, crate::MetricData::FloatGauge(_)));
        let has_gauge = snapshot
            .metrics
            .iter()
            .any(|m| matches!(m.value, crate::MetricData::Gauge(_)));
        assert!(has_float_gauge, "Should have float gauges");
        assert!(has_gauge, "Should have gauges");
    }

    #[tokio::test]
    async fn test_health_summary() {
        let registry = Arc::new(MetricsRegistry::new());
        let metrics = SystemMetrics::new(&registry);

        let summary = metrics.get_health_summary();
        assert!(summary.cpu_usage_percent >= 0.0);
        assert!(summary.cpu_usage_percent <= 100.0);
        assert!(summary.memory_total_bytes > 0);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn test_disk_io_collection() {
        let registry = Arc::new(MetricsRegistry::new());
        let metrics = SystemMetrics::new(&registry);

        metrics.collect();

        let disk_read = registry.gauge("system_disk_read_bytes", &[]);
        let disk_write = registry.gauge("system_disk_write_bytes", &[]);

        let _ = disk_read.get();
        let _ = disk_write.get();

        metrics.collect();
    }

    #[tokio::test]
    async fn test_new_gauges_initialized() {
        let registry = Arc::new(MetricsRegistry::new());
        let _metrics = SystemMetrics::new(&registry);

        let disk_read = registry.gauge("system_disk_read_bytes", &[]);
        let disk_write = registry.gauge("system_disk_write_bytes", &[]);
        let net_recv = registry.gauge("system_net_recv_bytes", &[]);
        let net_sent = registry.gauge("system_net_sent_bytes", &[]);

        assert_eq!(disk_read.get(), 0);
        assert_eq!(disk_write.get(), 0);
        assert_eq!(net_recv.get(), 0);
        assert_eq!(net_sent.get(), 0);
    }

    #[tokio::test]
    async fn test_memory_breakdown_gauges_collected() {
        let registry = Arc::new(MetricsRegistry::new());
        let metrics = SystemMetrics::new(&registry);
        metrics.collect();

        let memory_limit = registry.gauge("system_memory_limit_bytes", &[]).get();
        assert!(memory_limit > 0, "effective memory limit must be populated");

        let process_rss = registry.gauge("process_rss_bytes", &[]).get();
        let anon = registry.gauge("process_anon_rss_bytes", &[]).get();
        let file = registry.gauge("process_file_rss_bytes", &[]).get();
        if process_rss > 0 {
            assert!(
                anon <= process_rss,
                "anonymous {anon} exceeds process RSS {process_rss}"
            );
        }
        assert!(
            file <= process_rss || process_rss == 0,
            "file-backed {file} exceeds process RSS {process_rss}"
        );
    }
}
