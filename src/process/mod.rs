use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::hash::{Hash, Hasher};
use std::time::Instant;

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProcessSort {
    Cpu,
    Memory,
    Io,
    Pid,
}

impl ProcessSort {
    pub fn next(self) -> Self {
        match self {
            Self::Cpu => Self::Memory,
            Self::Memory => Self::Io,
            Self::Io => Self::Pid,
            Self::Pid => Self::Cpu,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU%",
            Self::Memory => "MEM",
            Self::Io => "I/O",
            Self::Pid => "PID",
        }
    }
}

pub struct ProcessInfo {
    pub pid: u32,
    pub start_time: u64,
    pub name: String,
    pub cpu_usage: f32,
    pub memory: u64,
    pub virtual_memory: u64,
    pub io_read_speed: f64,
    pub io_write_speed: f64,
    pub io_total_read: u64,
    pub io_total_written: u64,
    pub status: String,
}

pub struct ProcessListInfo {
    pub total_count: usize,
    pub processes: Vec<ProcessInfo>,
}

#[derive(Clone, Copy)]
struct CachedProc {
    start_time: u64,
    name_hash: u64,
    cpu: f32,
    total_read: u64,
    total_written: u64,
    io_read_speed: f64,
    io_write_speed: f64,
}

pub struct ProcessCollector {
    sys: System,
    last_cpu_refresh: Instant,
    cached_metrics: HashMap<u32, CachedProc>,
}

impl ProcessCollector {
    pub fn new() -> Self {
        let mut collector = Self {
            sys: System::new(),
            last_cpu_refresh: Instant::now(),
            cached_metrics: HashMap::new(),
        };
        collector.refresh(true, true);
        update_metrics_cache(&mut collector.cached_metrics, &collector.sys, 0.0);
        collector
    }

    pub fn reset_baseline(&mut self) {
        self.refresh(true, true);
        self.last_cpu_refresh = Instant::now();
        update_metrics_cache(&mut self.cached_metrics, &self.sys, 0.0);
    }

    pub fn collect_memory_only(&mut self, sort: ProcessSort) -> ProcessListInfo {
        self.refresh(false, false);
        self.build_list(sort, false)
    }

    pub fn collect_with_status(&mut self, sort: ProcessSort) -> (ProcessListInfo, bool) {
        let elapsed = self.last_cpu_refresh.elapsed().as_secs_f64();
        if self.last_cpu_refresh.elapsed() < sysinfo::MINIMUM_CPU_UPDATE_INTERVAL {
            return (self.collect_memory_only(sort), false);
        }

        self.refresh(true, true);
        self.last_cpu_refresh = Instant::now();
        update_metrics_cache(&mut self.cached_metrics, &self.sys, elapsed);

        (self.build_list(sort, true), true)
    }

    #[allow(dead_code)]
    pub fn collect(&mut self, sort: ProcessSort) -> ProcessListInfo {
        self.collect_with_status(sort).0
    }

    fn refresh(&mut self, with_cpu: bool, with_io: bool) {
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            refresh_kind(with_cpu, with_io),
        );
    }

    fn build_list(&self, sort: ProcessSort, fresh_metrics: bool) -> ProcessListInfo {
        let procs = self.sys.processes();
        let mut processes: Vec<ProcessInfo> = Vec::with_capacity(procs.len());

        for (pid, proc_data) in procs {
            let raw_pid = pid.as_u32();
            let start_time = proc_data.start_time();
            let name_h = hash_name(proc_data.name());

            let cached = self
                .cached_metrics
                .get(&raw_pid)
                .filter(|c| c.start_time == start_time && c.name_hash == name_h);

            let cpu_usage = if fresh_metrics {
                proc_data.cpu_usage().max(0.0)
            } else {
                cached.map_or(0.0, |c| c.cpu)
            };

            let (io_read_speed, io_write_speed, io_total_read, io_total_written) =
                if let Some(c) = cached {
                    (c.io_read_speed, c.io_write_speed, c.total_read, c.total_written)
                } else {
                    (0.0, 0.0, 0, 0)
                };

            processes.push(ProcessInfo {
                pid: raw_pid,
                start_time,
                name: proc_data.name().to_string_lossy().into_owned(),
                cpu_usage,
                memory: proc_data.memory(),
                virtual_memory: proc_data.virtual_memory(),
                io_read_speed,
                io_write_speed,
                io_total_read,
                io_total_written,
                status: format!("{:?}", proc_data.status()),
            });
        }

        sort_processes(&mut processes, sort);

        ProcessListInfo {
            total_count: processes.len(),
            processes,
        }
    }
}

fn refresh_kind(with_cpu: bool, with_io: bool) -> ProcessRefreshKind {
    let mut kind = ProcessRefreshKind::nothing().with_memory().without_tasks();
    if with_cpu {
        kind = kind.with_cpu();
    }
    if with_io {
        kind = kind.with_disk_usage();
    }
    kind
}

fn compute_rate(delta_bytes: u64, elapsed_secs: f64) -> f64 {
    if elapsed_secs > 0.0 && elapsed_secs.is_finite() {
        delta_bytes as f64 / elapsed_secs
    } else {
        0.0
    }
}

fn hash_name(name: &OsStr) -> u64 {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    hasher.finish()
}

fn update_metrics_cache(cache: &mut HashMap<u32, CachedProc>, sys: &System, elapsed_secs: f64) {
    let mut next = HashMap::with_capacity(sys.processes().len());
    for (pid, proc_data) in sys.processes() {
        let raw_pid = pid.as_u32();
        let start_time = proc_data.start_time();
        let name_h = hash_name(proc_data.name());
        let usage = proc_data.disk_usage();
        let total_read = usage.total_read_bytes;
        let total_written = usage.total_written_bytes;

        let (io_read_speed, io_write_speed) = match cache
            .get(&raw_pid)
            .filter(|prev| prev.start_time == start_time && prev.name_hash == name_h)
        {
            Some(prev) if elapsed_secs > 0.0 => (
                compute_rate(total_read.saturating_sub(prev.total_read), elapsed_secs),
                compute_rate(total_written.saturating_sub(prev.total_written), elapsed_secs),
            ),
            _ => (0.0, 0.0),
        };

        next.insert(
            raw_pid,
            CachedProc {
                start_time,
                name_hash: name_h,
                cpu: proc_data.cpu_usage().max(0.0),
                total_read,
                total_written,
                io_read_speed,
                io_write_speed,
            },
        );
    }
    *cache = next;
}

pub fn sort_processes(processes: &mut [ProcessInfo], sort: ProcessSort) {
    match sort {
        ProcessSort::Cpu => processes.sort_unstable_by(|a, b| {
            b.cpu_usage
                .total_cmp(&a.cpu_usage)
                .then_with(|| b.memory.cmp(&a.memory))
                .then_with(|| a.pid.cmp(&b.pid))
        }),
        ProcessSort::Memory => processes.sort_unstable_by(|a, b| {
            b.memory
                .cmp(&a.memory)
                .then_with(|| b.cpu_usage.total_cmp(&a.cpu_usage))
                .then_with(|| a.pid.cmp(&b.pid))
        }),
        ProcessSort::Io => processes.sort_unstable_by(|a, b| {
            let a_speed = a.io_read_speed + a.io_write_speed;
            let b_speed = b.io_read_speed + b.io_write_speed;
            let a_tot = a.io_total_read.saturating_add(a.io_total_written);
            let b_tot = b.io_total_read.saturating_add(b.io_total_written);
            b_speed
                .total_cmp(&a_speed)
                .then_with(|| b_tot.cmp(&a_tot))
                .then_with(|| b.cpu_usage.total_cmp(&a.cpu_usage))
                .then_with(|| a.pid.cmp(&b.pid))
        }),
        ProcessSort::Pid => processes.sort_unstable_by_key(|p| p.pid),
    }
}

pub fn filter_process<'a>(
    processes: &'a [ProcessInfo],
    query: &str,
) -> Vec<&'a ProcessInfo> {
    if query.is_empty() {
        return processes.iter().collect();
    }

    if query.is_ascii() {
        let needle = query.as_bytes();
        processes
            .iter()
            .filter(|process| contains_ignore_ascii_case(process.name.as_bytes(), needle))
            .collect()
    } else {
        let query = query.to_lowercase();
        processes
            .iter()
            .filter(|process| process.name.to_lowercase().contains(&query))
            .collect()
    }
}

fn contains_ignore_ascii_case(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

#[cfg(test)]
mod tests {
    use super::{
        compute_rate, filter_process, sort_processes, ProcessCollector, ProcessInfo, ProcessSort,
    };

    fn make_proc(pid: u32, name: &str, cpu: f32, mem: u64) -> ProcessInfo {
        ProcessInfo {
            pid,
            start_time: 1_000,
            name: name.to_string(),
            cpu_usage: cpu,
            memory: mem,
            virtual_memory: mem * 2,
            io_read_speed: 0.0,
            io_write_speed: 0.0,
            io_total_read: 0,
            io_total_written: 0,
            status: "Run".to_string(),
        }
    }

    #[test]
    fn collects_running_processes() {
        let mut collector = ProcessCollector::new();
        let list = collector.collect(ProcessSort::Cpu);
        assert!(list.total_count > 0);
        assert_eq!(list.total_count, list.processes.len());
    }

    #[test]
    fn skips_process_cpu_refresh_before_minimum_interval() {
        let mut collector = ProcessCollector::new();
        let (_, cpu_updated) = collector.collect_with_status(ProcessSort::Cpu);
        assert!(!cpu_updated);
    }

    #[test]
    fn refreshes_process_cpu_after_minimum_interval() {
        let mut collector = ProcessCollector::new();
        let mem_only = collector.collect_memory_only(ProcessSort::Pid);
        assert!(mem_only.total_count > 0);

        std::thread::sleep(
            sysinfo::MINIMUM_CPU_UPDATE_INTERVAL + std::time::Duration::from_millis(30),
        );
        let (updated, cpu_updated) = collector.collect_with_status(ProcessSort::Cpu);
        assert!(cpu_updated);
        assert!(updated.total_count > 0);
    }

    #[test]
    fn sorts_processes_by_cpu_memory_and_pid() {
        let mut list = vec![
            make_proc(30, "proc-30", 5.0, 300),
            make_proc(10, "proc-10", 25.0, 100),
            make_proc(20, "proc-20", 10.0, 500),
        ];

        sort_processes(&mut list, ProcessSort::Cpu);
        assert_eq!(
            list.iter().map(|p| p.pid).collect::<Vec<_>>(),
            vec![10, 20, 30]
        );

        sort_processes(&mut list, ProcessSort::Memory);
        assert_eq!(
            list.iter().map(|p| p.pid).collect::<Vec<_>>(),
            vec![20, 30, 10]
        );

        sort_processes(&mut list, ProcessSort::Pid);
        assert_eq!(
            list.iter().map(|p| p.pid).collect::<Vec<_>>(),
            vec![10, 20, 30]
        );
    }

    #[test]
    fn filters_processes_by_name() {
        let processes = vec![
            make_proc(10, "firefox", 5.0, 300),
            make_proc(20, "chrome", 10.0, 500),
            make_proc(30, "terminal", 2.0, 100),
        ];

        let result = filter_process(&processes, "firefox");

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].pid, 10);
    }

    #[test]
    fn filters_processes_case_insensitively() {
        let processes = vec![
            make_proc(10, "Firefox", 5.0, 300),
            make_proc(20, "chrome", 10.0, 500),
        ];

        let result = filter_process(&processes, "FIREFOX");

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].pid, 10);
    }

    #[test]
    fn filters_processes_by_substring() {
        let processes = vec![
            make_proc(10, "firefox-bin", 5.0, 300),
            make_proc(20, "chrome", 10.0, 500),
        ];

        let result = filter_process(&processes, "fox-b");

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].pid, 10);
    }

    #[test]
    fn empty_query_returns_all_processes() {
        let processes = vec![
            make_proc(10, "firefox", 5.0, 300),
            make_proc(20, "chrome", 10.0, 500),
        ];

        assert_eq!(filter_process(&processes, "").len(), 2);
    }

    #[test]
    fn filters_non_ascii_queries() {
        let processes = vec![
            make_proc(10, "Ação", 5.0, 300),
            make_proc(20, "chrome", 10.0, 500),
        ];

        let result = filter_process(&processes, "AÇÃO");

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].pid, 10);
    }

    #[test]
    fn returns_empty_when_process_is_not_found() {
        let processes = vec![
            make_proc(10, "firefox", 5.0, 300),
            make_proc(20, "chrome", 10.0, 500),
        ];

        let result = filter_process(&processes, "inexistente");

        assert!(result.is_empty());
    }

    #[test]
    fn cycles_process_sort_modes() {
        assert_eq!(ProcessSort::Cpu.next(), ProcessSort::Memory);
        assert_eq!(ProcessSort::Memory.next(), ProcessSort::Io);
        assert_eq!(ProcessSort::Io.next(), ProcessSort::Pid);
        assert_eq!(ProcessSort::Pid.next(), ProcessSort::Cpu);
    }

    #[test]
    fn sorts_processes_by_io_throughput_and_computes_rate() {
        let p1 = make_proc(1, "idle", 10.0, 100);
        let mut p2 = make_proc(2, "writer", 1.0, 100);
        p2.io_write_speed = 5_000.0;
        let mut p3 = make_proc(3, "reader", 1.0, 100);
        p3.io_read_speed = 12_000.0;
        p3.io_write_speed = 500.0;
        let mut list = vec![p1, p2, p3];

        sort_processes(&mut list, ProcessSort::Io);
        assert_eq!(
            list.iter().map(|p| p.pid).collect::<Vec<_>>(),
            vec![3, 2, 1]
        );
        assert_eq!(compute_rate(2048, 2.0), 1024.0);
        assert_eq!(compute_rate(2048, 0.0), 0.0);
    }
}