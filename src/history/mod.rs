use std::collections::{HashMap, HashSet};
use std::cmp::Ordering;
use std::time::Instant;

use crate::{
    hardware::HardwareInfo,
    network::NetworkInfo,
    process::{ProcessInfo, ProcessListInfo},
};

pub const MAX_HISTORY_SAMPLES: usize = 60;

pub const MAX_TRACKED_PROCESSES: usize = 30;

#[derive(Clone)]
pub struct SampleSeries {
    values: Vec<f32>,
    head: usize,
    capacity: usize,
}

impl SampleSeries {
    pub fn new(capacity: usize) -> Self {
        Self {
            values: Vec::new(),
            head: 0,
            capacity: capacity.max(1),
        }
    }

    pub fn push(&mut self, value: f64) {
        let sanitized = if value.is_finite() {
            value.max(0.0).min(f32::MAX as f64) as f32
        } else {
            0.0
        };

        if self.values.len() < self.capacity {
            self.values.push(sanitized);
        } else {
            self.values[self.head] = sanitized;
            self.head = (self.head + 1) % self.capacity;
        }
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    fn iter(&self) -> impl Iterator<Item = f32> + '_ {
        self.values[self.head..]
            .iter()
            .chain(&self.values[..self.head])
            .copied()
    }

    pub fn fill_u64(&self, out: &mut Vec<u64>) {
        out.clear();
        out.extend(self.iter().map(|v| v.round() as u64));
    }

    pub fn fill_chart_points(&self, out: &mut Vec<(f64, f64)>) {
        out.clear();
        let len = self.values.len();
        out.extend(
            self.iter()
                .enumerate()
                .map(|(idx, val)| (-((len - 1 - idx) as f64), val as f64)),
        );
    }

    pub fn as_u64_vec(&self) -> Vec<u64> {
        let mut out = Vec::with_capacity(self.values.len());
        self.fill_u64(&mut out);
        out
    }

    pub fn as_chart_points(&self) -> Vec<(f64, f64)> {
        let mut out = Vec::with_capacity(self.values.len());
        self.fill_chart_points(&mut out);
        out
    }

    pub fn max_value(&self) -> f64 {
        self.values.iter().copied().fold(0.0_f32, f32::max) as f64
    }

    pub fn latest(&self) -> Option<f64> {
        if self.values.is_empty() {
            return None;
        }
        let idx = (self.head + self.values.len() - 1) % self.values.len();
        Some(self.values[idx] as f64)
    }
}

pub struct ProcessHistoryEntry {
    pub start_time: u64,
    pub name: Box<str>,
    pub cpu: SampleSeries,
    pub mem_mb: SampleSeries,
    last_seen: u64,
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
    pinned_pid: Option<u32>,
    tick: u64,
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
            pinned_pid: None,
            tick: 0,
            last_recorded_at: None,
        }
    }

    pub fn set_pinned_pid(&mut self, pid: Option<u32>) {
        self.pinned_pid = pid;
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
        let mut active_ifaces: HashSet<&str> = HashSet::with_capacity(net.interfaces.len());

        for iface in &net.interfaces {
            total_down += iface.download_speed.max(0.0);
            total_up += iface.upload_speed.max(0.0);
            active_ifaces.insert(iface.name.as_str());

            if !self.net_interfaces.contains_key(iface.name.as_str()) {
                self.net_interfaces.insert(
                    iface.name.clone(),
                    (
                        SampleSeries::new(MAX_HISTORY_SAMPLES),
                        SampleSeries::new(MAX_HISTORY_SAMPLES),
                    ),
                );
            }
            if let Some((down, up)) = self.net_interfaces.get_mut(iface.name.as_str()) {
                down.push(iface.download_speed);
                up.push(iface.upload_speed);
            }
        }
        self.net_interfaces
            .retain(|name, _| active_ifaces.contains(name.as_str()));

        self.net_total_down.push(total_down);
        self.net_total_up.push(total_up);

        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        let keep = select_tracked(&procs.processes);

        for (i, proc_info) in procs.processes.iter().enumerate() {
            if let Some(keep) = &keep {
                if !keep[i] && Some(proc_info.pid) != self.pinned_pid {
                    continue;
                }
            }

            let mem_mb = proc_info.memory as f64 / (1024.0 * 1024.0);
            let cpu = proc_info.cpu_usage as f64;

            let reused = match self.processes.get_mut(&proc_info.pid) {
                Some(entry)
                    if entry.start_time == proc_info.start_time
                        && &*entry.name == proc_info.name.as_str() =>
                {
                    entry.cpu.push(cpu);
                    entry.mem_mb.push(mem_mb);
                    entry.last_seen = tick;
                    true
                }
                _ => false,
            };

            if !reused {
                let mut cpu_series = SampleSeries::new(MAX_HISTORY_SAMPLES);
                let mut mem_series = SampleSeries::new(MAX_HISTORY_SAMPLES);
                cpu_series.push(cpu);
                mem_series.push(mem_mb);
                self.processes.insert(
                    proc_info.pid,
                    ProcessHistoryEntry {
                        start_time: proc_info.start_time,
                        name: proc_info.name.as_str().into(),
                        cpu: cpu_series,
                        mem_mb: mem_series,
                        last_seen: tick,
                    },
                );
            }
        }

        self.processes.retain(|_, entry| entry.last_seen == tick);
    }

    pub fn sample_count(&self) -> usize {
        self.cpu_usage.len()
    }
}

fn select_tracked(list: &[ProcessInfo]) -> Option<Vec<bool>> {
    let n = list.len();
    if MAX_TRACKED_PROCESSES == 0 || n <= MAX_TRACKED_PROCESSES {
        return None;
    }

    let mut keep = vec![false; n];
    let mut idx: Vec<usize> = (0..n).collect();
    let k = MAX_TRACKED_PROCESSES - 1;

    idx.select_nth_unstable_by(k, |&a, &b| {
        list[b].cpu_usage.total_cmp(&list[a].cpu_usage)
    });
    for &i in &idx[..=k] {
        keep[i] = true;
    }

    idx.select_nth_unstable_by(k, |&a, &b| -> Ordering { list[b].memory.cmp(&list[a].memory) });
    for &i in &idx[..=k] {
        keep[i] = true;
    }

    Some(keep)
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

    use super::{MAX_HISTORY_SAMPLES, MAX_TRACKED_PROCESSES, MetricsHistory, SampleSeries};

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
                io_read_speed: 0.0,
                io_write_speed: 0.0,
                io_total_read: 0,
                io_total_written: 0,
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
    fn ring_buffer_keeps_chronological_order() {
        let mut series = SampleSeries::new(3);
        for i in 1..=5 {
            series.push(i as f64);
        }
        assert_eq!(series.as_u64_vec(), vec![3, 4, 5]);
        assert_eq!(series.latest(), Some(5.0));

        let mut buf = Vec::new();
        series.fill_u64(&mut buf);
        assert_eq!(buf, vec![3, 4, 5]);
    }

    #[test]
    fn empty_series_is_safe() {
        let series = SampleSeries::new(10);
        assert_eq!(series.len(), 0);
        assert!(series.as_chart_points().is_empty());
        assert!(series.as_u64_vec().is_empty());
        assert_eq!(series.latest(), None);
        assert_eq!(series.max_value(), 0.0);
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

        history.record_snapshot(
            &hw,
            &net,
            &dummy_procs(vec![(101, 500, "alpha", 10.0), (202, 600, "beta", 20.0)]),
        );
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

        history.record_snapshot(&hw, &net, &dummy_procs(vec![(42, 1000, "firefox", 80.0)]));
        history.record_snapshot(&hw, &net, &dummy_procs(vec![(42, 1000, "firefox", 70.0)]));
        assert_eq!(history.processes.get(&42).unwrap().cpu.len(), 2);

        history.record_snapshot(&hw, &net, &dummy_procs(vec![(42, 1200, "curl", 5.0)]));
        let entry = history.processes.get(&42).unwrap();
        assert_eq!(&*entry.name, "curl");
        assert_eq!(entry.start_time, 1200);
        assert_eq!(entry.cpu.len(), 1);
        assert_eq!(entry.cpu.latest(), Some(5.0));

        history.record_snapshot(&hw, &net, &dummy_procs(vec![(42, 1200, "grep", 1.0)]));
        let entry2 = history.processes.get(&42).unwrap();
        assert_eq!(&*entry2.name, "grep");
        assert_eq!(entry2.cpu.len(), 1);
        assert_eq!(entry2.cpu.latest(), Some(1.0));
    }

    #[test]
    fn tracks_only_top_processes_plus_pinned() {
        let mut history = MetricsHistory::new();
        let hw = dummy_hw();
        let net = NetworkInfo {
            interfaces: Vec::new(),
        };

        let items: Vec<(u32, u64, &str, f32)> =
            (0..100).map(|i| (i as u32, 1, "proc", i as f32)).collect();
        history.set_pinned_pid(Some(0));
        history.record_snapshot(&hw, &net, &dummy_procs(items));

        assert!(history.processes.len() <= 2 * MAX_TRACKED_PROCESSES + 1);
        assert!(history.processes.contains_key(&0));
        assert!(history.processes.contains_key(&99));
    }

    #[test]
    fn rejects_invalid_or_duplicate_samples() {
        let mut history = MetricsHistory::new();
        let hw = dummy_hw();
        let net = NetworkInfo {
            interfaces: Vec::new(),
        };
        let procs = dummy_procs(vec![(1, 100, "init", 1.0)]);

        assert!(!history.record_valid(&hw, false, &net, true, &procs, true));
        assert!(!history.record_valid(&hw, true, &net, false, &procs, true));
        assert!(!history.record_valid(&hw, true, &net, true, &procs, false));
        assert_eq!(history.sample_count(), 0);

        assert!(history.record_valid(&hw, true, &net, true, &procs, true));
        assert_eq!(history.sample_count(), 1);

        assert!(!history.record_valid(&hw, true, &net, true, &procs, true));
        assert_eq!(history.sample_count(), 1);

        std::thread::sleep(
            sysinfo::MINIMUM_CPU_UPDATE_INTERVAL + std::time::Duration::from_millis(30),
        );
        assert!(history.record_valid(&hw, true, &net, true, &procs, true));
        assert_eq!(history.sample_count(), 2);
    }
}