use std::collections::HashMap;
use std::time::Instant;

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProcessSort {
    Cpu,
    Memory,
    Pid,
}

impl ProcessSort {
    pub fn next(self) -> Self {
        match self {
            Self::Cpu => Self::Memory,
            Self::Memory => Self::Pid,
            Self::Pid => Self::Cpu,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU%",
            Self::Memory => "MEM",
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
    pub status: String,
}

pub struct ProcessListInfo {
    pub total_count: usize,
    pub processes: Vec<ProcessInfo>,
}

pub struct ProcessCollector {
    sys: System,
    last_cpu_refresh: Instant,
    cached_cpu: HashMap<u32, (u64, String, f32)>,
}

impl ProcessCollector {
    pub fn new() -> Self {
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .without_tasks(),
        );

        let cached_cpu = build_cpu_cache(&sys);

        Self {
            sys,
            last_cpu_refresh: Instant::now(),
            cached_cpu,
        }
    }

    pub fn reset_baseline(&mut self) {
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .without_tasks(),
        );
        self.last_cpu_refresh = Instant::now();
        self.cached_cpu = build_cpu_cache(&self.sys);
    }

    pub fn collect_memory_only(&mut self, sort: ProcessSort) -> ProcessListInfo {
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_memory()
                .without_tasks(),
        );

        let mut processes: Vec<ProcessInfo> = self
            .sys
            .processes()
            .iter()
            .map(|(pid, proc_data)| {
                let raw_pid = pid.as_u32();
                let start_time = proc_data.start_time();
                let name = proc_data.name().to_string_lossy().into_owned();
                let cpu_usage = self
                    .cached_cpu
                    .get(&raw_pid)
                    .filter(|(st, cached_name, _)| *st == start_time && *cached_name == name)
                    .map(|(_, _, cpu)| *cpu)
                    .unwrap_or(0.0);

                ProcessInfo {
                    pid: raw_pid,
                    start_time,
                    name,
                    cpu_usage,
                    memory: proc_data.memory(),
                    virtual_memory: proc_data.virtual_memory(),
                    status: format!("{:?}", proc_data.status()),
                }
            })
            .collect();

        sort_processes(&mut processes, sort);

        ProcessListInfo {
            total_count: processes.len(),
            processes,
        }
    }

    pub fn collect_with_status(&mut self, sort: ProcessSort) -> (ProcessListInfo, bool) {
        if self.last_cpu_refresh.elapsed() < sysinfo::MINIMUM_CPU_UPDATE_INTERVAL {
            return (self.collect_memory_only(sort), false);
        }

        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .without_tasks(),
        );
        self.last_cpu_refresh = Instant::now();
        self.cached_cpu = build_cpu_cache(&self.sys);

        let mut processes: Vec<ProcessInfo> = self
            .sys
            .processes()
            .iter()
            .map(|(pid, proc_data)| ProcessInfo {
                pid: pid.as_u32(),
                start_time: proc_data.start_time(),
                name: proc_data.name().to_string_lossy().into_owned(),
                cpu_usage: proc_data.cpu_usage().max(0.0),
                memory: proc_data.memory(),
                virtual_memory: proc_data.virtual_memory(),
                status: format!("{:?}", proc_data.status()),
            })
            .collect();

        sort_processes(&mut processes, sort);

        (
            ProcessListInfo {
                total_count: processes.len(),
                processes,
            },
            true,
        )
    }

    #[allow(dead_code)]
    pub fn collect(&mut self, sort: ProcessSort) -> ProcessListInfo {
        self.collect_with_status(sort).0
    }
}

fn build_cpu_cache(sys: &System) -> HashMap<u32, (u64, String, f32)> {
    sys.processes()
        .iter()
        .map(|(pid, proc_data)| {
            (
                pid.as_u32(),
                (
                    proc_data.start_time(),
                    proc_data.name().to_string_lossy().into_owned(),
                    proc_data.cpu_usage().max(0.0),
                ),
            )
        })
        .collect()
}

pub fn sort_processes(processes: &mut [ProcessInfo], sort: ProcessSort) {
    match sort {
        ProcessSort::Cpu => processes.sort_by(|a, b| {
            b.cpu_usage
                .total_cmp(&a.cpu_usage)
                .then_with(|| b.memory.cmp(&a.memory))
                .then_with(|| a.pid.cmp(&b.pid))
        }),
        ProcessSort::Memory => processes.sort_by(|a, b| {
            b.memory
                .cmp(&a.memory)
                .then_with(|| b.cpu_usage.total_cmp(&a.cpu_usage))
                .then_with(|| a.pid.cmp(&b.pid))
        }),
        ProcessSort::Pid => processes.sort_by(|a, b| a.pid.cmp(&b.pid)),
    }
}

pub fn filter_process<'a>(
    processes: &'a [ProcessInfo],
    query: &str,
) -> Vec<&'a ProcessInfo> {
    let query = query.to_lowercase();

    processes
        .iter()
        .filter(|process| process.name.to_lowercase().contains(&query))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        filter_process, ProcessCollector, ProcessInfo, ProcessSort, sort_processes,
    };

    fn make_proc(pid: u32, name: &str, cpu: f32, mem: u64) -> ProcessInfo {
        ProcessInfo {
            pid,
            start_time: 1_000,
            name: name.to_string(),
            cpu_usage: cpu,
            memory: mem,
            virtual_memory: mem * 2,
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
        assert_eq!(ProcessSort::Memory.next(), ProcessSort::Pid);
        assert_eq!(ProcessSort::Pid.next(), ProcessSort::Cpu);
    }
}
