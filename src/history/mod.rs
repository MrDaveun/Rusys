use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

use crate::{
    hardware::HardwareInfo,
    network::NetworkInfo,
    process::ProcessListInfo,
};

pub const MAX_HISTORY_SAMPLES: usize = 60;

#[derive(Clone)]
pub struct SampleSeries {
    values: VecDeque<f64>,
    capacity: usize,
}

impl SampleSeries {
    pub fn new(capacity: usize) -> Self {
        Self {
            values: VecDeque::with_capacity(capacity),
            capacity: capacity.max(1),
        }
    }

    pub fn push(&mut self, value: f64) {
        if self.values.len() >= self.capacity {
            self.values.pop_front();
        }
        let sanitized = if value.is_finite() {
            value.max(0.0)
        } else {
            0.0
        };
        self.values.push_back(sanitized);
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn as_u64_vec(&self) -> Vec<u64> {
        self.values.iter().map(|v| v.round() as u64).collect()
    }

    pub fn as_chart_points(&self) -> Vec<(f64, f64)> {
        let len = self.values.len();
        if len == 0 {
            return Vec::new();
        }
        self.values
            .iter()
            .enumerate()
            .map(|(idx, &val)| {
                let x = -((len - 1 - idx) as f64);
                (x, val)
            })
            .collect()
    }

    pub fn max_value(&self) -> f64 {
        self.values.iter().copied().fold(0.0_f64, f64::max)
    }

    pub fn latest(&self) -> Option<f64> {
        self.values.back().copied()
    }
}

pub struct ProcessHistoryEntry {
    pub start_time: u64,
    pub name: String,
    pub cpu: SampleSeries,
    pub mem_mb: SampleSeries,
}

pub struct MetricsHistory {
    pub cpu_usage: SampleSeries,
    pub ram_usage_pct: SampleSeries,
    pub swap_usage_pct: SampleSeries,
    pub per_core: Vec<SampleSeries>,
    pub net_total_down: SampleSeries,
    pub net_total_up: SampleSeries,
    pub net_interfaces: HashMap<String, (SampleSeries, SampleSeries)>,
    pub processes: HashMap<u32, ProcessHistoryEntry>,
    last_recorded_at: Option<Instant>,
}

impl MetricsHistory {
    pub fn new() -> Self {
        Self {
            cpu_usage: SampleSeries::new(MAX_HISTORY_SAMPLES),
            ram_usage_pct: SampleSeries::new(MAX_HISTORY_SAMPLES),
            swap_usage_pct: SampleSeries::new(MAX_HISTORY_SAMPLES),
            per_core: Vec::new(),
            net_total_down: SampleSeries::new(MAX_HISTORY_SAMPLES),
            net_total_up: SampleSeries::new(MAX_HISTORY_SAMPLES),
            net_interfaces: HashMap::new(),
            processes: HashMap::new(),
            last_recorded_at: None,
        }
    }

    pub fn record_valid(
        &mut self,
        hw: &HardwareInfo,
        cpu_updated: bool,
        net: &NetworkInfo,
        net_valid: bool,
        procs: &ProcessListInfo,
        proc_cpu_updated: bool,
    ) -> bool {
        if !cpu_updated || !net_valid || !proc_cpu_updated {
            return false;
        }

        if let Some(last) = self.last_recorded_at {
            if last.elapsed() < sysinfo::MINIMUM_CPU_UPDATE_INTERVAL {
                return false;
            }
        }

        self.record_snapshot(hw, net, procs);
        self.last_recorded_at = Some(Instant::now());
        true
    }

    fn record_snapshot(&mut self, hw: &HardwareInfo, net: &NetworkInfo, procs: &ProcessListInfo) {
        self.cpu_usage.push(hw.cpu.usage_percent as f64);
        self.ram_usage_pct
            .push(percent_u64(hw.ram.used, hw.ram.total));
        self.swap_usage_pct
            .push(percent_u64(hw.swap.used, hw.swap.total));

        if self.per_core.len() != hw.cpu.cores_usage.len() {
            self.per_core = (0..hw.cpu.cores_usage.len())
                .map(|_| SampleSeries::new(MAX_HISTORY_SAMPLES))
                .collect();
        }
        for (series, core) in self.per_core.iter_mut().zip(&hw.cpu.cores_usage) {
            series.push(core.usage_percent as f64);
        }

        let mut total_down = 0.0_f64;
        let mut total_up = 0.0_f64;
        let mut active_ifaces = HashSet::with_capacity(net.interfaces.len());

        for iface in &net.interfaces {
            total_down += iface.download_speed.max(0.0);
            total_up += iface.upload_speed.max(0.0);
            active_ifaces.insert(iface.name.clone());

            let entry = self.net_interfaces.entry(iface.name.clone()).or_insert_with(|| {
                (
                    SampleSeries::new(MAX_HISTORY_SAMPLES),
                    SampleSeries::new(MAX_HISTORY_SAMPLES),
                )
            });
            entry.0.push(iface.download_speed);
            entry.1.push(iface.upload_speed);
        }
        self.net_interfaces
            .retain(|name, _| active_ifaces.contains(name));

        self.net_total_down.push(total_down);
        self.net_total_up.push(total_up);

        let mut active_pids = HashSet::with_capacity(procs.processes.len());
        for proc_info in &procs.processes {
            active_pids.insert(proc_info.pid);
            let mem_mb = proc_info.memory as f64 / (1024.0 * 1024.0);
            let cpu = proc_info.cpu_usage as f64;

            let matches_existing = self
                .processes
                .get(&proc_info.pid)
                .map(|entry| {
                    entry.start_time == proc_info.start_time && entry.name == proc_info.name
                })
                .unwrap_or(false);

            if matches_existing {
                if let Some(entry) = self.processes.get_mut(&proc_info.pid) {
                    entry.cpu.push(cpu);
                    entry.mem_mb.push(mem_mb);
                }
            } else {
                let mut cpu_series = SampleSeries::new(MAX_HISTORY_SAMPLES);
                let mut mem_series = SampleSeries::new(MAX_HISTORY_SAMPLES);
                cpu_series.push(cpu);
                mem_series.push(mem_mb);
                self.processes.insert(
                    proc_info.pid,
                    ProcessHistoryEntry {
                        start_time: proc_info.start_time,
                        name: proc_info.name.clone(),
                        cpu: cpu_series,
                        mem_mb: mem_series,
                    },
                );
            }
        }
        self.processes.retain(|pid, _| active_pids.contains(pid));
    }

    pub fn sample_count(&self) -> usize {
        self.cpu_usage.len()
    }
}

fn percent_u64(used: u64, total: u64) -> f64 {
    if total > 0 {
        ((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        hardware::{CpuCoreInfo, CpuInfo, HardwareInfo, RamInfo, SwapInfo},
        network::NetworkInfo,
        process::{ProcessInfo, ProcessListInfo},
    };

    use super::{MAX_HISTORY_SAMPLES, MetricsHistory, SampleSeries};

    fn dummy_hw() -> HardwareInfo {
        HardwareInfo {
            cpu: CpuInfo {
                name: "TestCPU".to_string(),
                manufacturer: "Test".to_string(),
                frequency: 3000,
                cores: 1,
                usage_percent: 25.0,
                cores_usage: vec![CpuCoreInfo {
                    name: "CPU0".to_string(),
                    usage_percent: 25.0,
                    frequency: 3000,
                }],
            },
            ram: RamInfo {
                total: 1000,
                used: 500,
                available: 500,
            },
            swap: SwapInfo {
                total: 1000,
                used: 100,
                free: 900,
            },
            disks: Vec::new(),
        }
    }

    fn dummy_procs(items: Vec<(u32, u64, &str, f32)>) -> ProcessListInfo {
        let processes: Vec<ProcessInfo> = items
            .into_iter()
            .map(|(pid, start_time, name, cpu_usage)| ProcessInfo {
                pid,
                start_time,
                name: name.to_string(),
                cpu_usage,
                memory: 1024 * 1024,
                virtual_memory: 2 * 1024 * 1024,
                status: "Run".to_string(),
            })
            .collect();
        ProcessListInfo {
            total_count: processes.len(),
            processes,
        }
    }

    #[test]
    fn limits_series_to_capacity() {
        let mut series = SampleSeries::new(MAX_HISTORY_SAMPLES);
        for i in 0..95 {
            series.push(i as f64);
        }

        assert_eq!(series.len(), MAX_HISTORY_SAMPLES);
        let points = series.as_chart_points();
        assert_eq!(points.len(), MAX_HISTORY_SAMPLES);
        assert_eq!(
            points.first(),
            Some(&(-(MAX_HISTORY_SAMPLES as f64 - 1.0), 35.0))
        );
        assert_eq!(points.last(), Some(&(0.0, 94.0)));
        assert_eq!(series.latest(), Some(94.0));
        assert_eq!(series.max_value(), 94.0);
    }

    #[test]
    fn produces_sparkline_u64_values() {
        let mut series = SampleSeries::new(5);
        series.push(12.4);
        series.push(48.6);
        series.push(f64::NAN);
        assert_eq!(series.as_u64_vec(), vec![12, 49, 0]);
    }

    #[test]
    fn removes_terminated_pids_from_history() {
        let mut history = MetricsHistory::new();
        let hw = dummy_hw();
        let net = NetworkInfo {
            interfaces: Vec::new(),
        };

        history.record_snapshot(&hw, &net, &dummy_procs(vec![(101, 500, "alpha", 10.0), (202, 600, "beta", 20.0)]));
        assert!(history.processes.contains_key(&101));
        assert!(history.processes.contains_key(&202));

        history.record_snapshot(&hw, &net, &dummy_procs(vec![(101, 500, "alpha", 15.0)]));
        assert!(history.processes.contains_key(&101));
        assert!(!history.processes.contains_key(&202));
    }

    #[test]
    fn resets_history_when_pid_is_reused_by_different_process() {
        let mut history = MetricsHistory::new();
        let hw = dummy_hw();
        let net = NetworkInfo {
            interfaces: Vec::new(),
        };

        // Original process with PID 42
        history.record_snapshot(&hw, &net, &dummy_procs(vec![(42, 1000, "firefox", 80.0)]));
        history.record_snapshot(&hw, &net, &dummy_procs(vec![(42, 1000, "firefox", 70.0)]));
        assert_eq!(history.processes.get(&42).unwrap().cpu.len(), 2);

        // OS reuses PID 42 with a new start_time
        history.record_snapshot(&hw, &net, &dummy_procs(vec![(42, 1200, "curl", 5.0)]));
        let entry = history.processes.get(&42).unwrap();
        assert_eq!(entry.name, "curl");
        assert_eq!(entry.start_time, 1200);
        assert_eq!(entry.cpu.len(), 1);
        assert_eq!(entry.cpu.latest(), Some(5.0));

        // Same 1s start_time bucket but different executable name also resets
        history.record_snapshot(&hw, &net, &dummy_procs(vec![(42, 1200, "grep", 1.0)]));
        let entry2 = history.processes.get(&42).unwrap();
        assert_eq!(entry2.name, "grep");
        assert_eq!(entry2.cpu.len(), 1);
        assert_eq!(entry2.cpu.latest(), Some(1.0));
    }

    #[test]
    fn rejects_invalid_or_duplicate_samples() {
        let mut history = MetricsHistory::new();
        let hw = dummy_hw();
        let net = NetworkInfo {
            interfaces: Vec::new(),
        };
        let procs = dummy_procs(vec![(1, 100, "init", 1.0)]);

        // Invalid partial samples are never recorded
        assert!(!history.record_valid(&hw, false, &net, true, &procs, true));
        assert!(!history.record_valid(&hw, true, &net, false, &procs, true));
        assert!(!history.record_valid(&hw, true, &net, true, &procs, false));
        assert_eq!(history.sample_count(), 0);

        // First fully valid sample is accepted
        assert!(history.record_valid(&hw, true, &net, true, &procs, true));
        assert_eq!(history.sample_count(), 1);

        // Immediate consecutive call within MINIMUM_CPU_UPDATE_INTERVAL is rejected
        assert!(!history.record_valid(&hw, true, &net, true, &procs, true));
        assert_eq!(history.sample_count(), 1);

        // Next valid sample after MINIMUM_CPU_UPDATE_INTERVAL is accepted
        std::thread::sleep(
            sysinfo::MINIMUM_CPU_UPDATE_INTERVAL + std::time::Duration::from_millis(30),
        );
        assert!(history.record_valid(&hw, true, &net, true, &procs, true));
        assert_eq!(history.sample_count(), 2);
    }
}
