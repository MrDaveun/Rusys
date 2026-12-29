use std::collections::HashMap;
use std::time::Instant;

use sysinfo::{CpuRefreshKind, Disks, MemoryRefreshKind, RefreshKind, System};

pub struct CpuCoreInfo {
    pub name: String,
    pub usage_percent: f32,
    pub frequency: u64,
}

pub struct CpuInfo {
    pub name: String,
    pub manufacturer: String,
    pub frequency: u64,
    pub cores: usize,
    pub usage_percent: f32,
    pub cores_usage: Vec<CpuCoreInfo>,
}

pub struct RamInfo {
    pub total: u64,
    pub used: u64,
    pub available: u64,
}

pub struct SwapInfo {
    pub total: u64,
    pub used: u64,
    pub free: u64,
}

pub struct DiskInfo {
    pub name: String,
    pub mount_point: String,
    pub file_system: String,
    pub total: u64,
    pub used: u64,
    pub available: u64,
    pub io_read_speed: f64,
    pub io_write_speed: f64,
    pub io_total_read: u64,
    pub io_total_written: u64,
}

pub struct HardwareInfo {
    pub cpu: CpuInfo,
    pub ram: RamInfo,
    pub swap: SwapInfo,
    pub disks: Vec<DiskInfo>,
}

struct DiskIoState {
    total_read: u64,
    total_written: u64,
    read_speed: f64,
    write_speed: f64,
}

pub struct HardwareCollector {
    sys: System,
    disks: Disks,
    last_cpu_refresh: Instant,
    last_disk_io_refresh: Instant,
    disk_io: HashMap<String, DiskIoState>,
}

impl HardwareCollector {
    pub fn new_deferred() -> Self {
        let mut sys = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::everything())
                .with_memory(MemoryRefreshKind::everything()),
        );
        sys.refresh_cpu_all();
        let disks = Disks::new_with_refreshed_list();
        let mut disk_io = HashMap::new();
        update_disk_io(&mut disk_io, &disks, 0.0);

        let now = Instant::now();
        Self {
            sys,
            disks,
            last_cpu_refresh: now,
            last_disk_io_refresh: now,
            disk_io,
        }
    }

    #[allow(dead_code)]
    pub fn new() -> Self {
        let mut collector = Self::new_deferred();
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        collector.reset_cpu_baseline();
        collector
    }

    pub fn reset_cpu_baseline(&mut self) {
        self.sys.refresh_cpu_all();
        self.disks.refresh(true);
        let now = Instant::now();
        self.last_cpu_refresh = now;
        self.last_disk_io_refresh = now;
        update_disk_io(&mut self.disk_io, &self.disks, 0.0);
    }

    pub fn refresh_memory_and_disks(&mut self) {
        self.sys.refresh_memory();
        self.disks.refresh(true);
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_disk_io_refresh).as_secs_f64();
        self.last_disk_io_refresh = now;
        update_disk_io(&mut self.disk_io, &self.disks, elapsed);
    }

    pub fn refresh_cpu_if_ready(&mut self) -> bool {
        if self.last_cpu_refresh.elapsed() >= sysinfo::MINIMUM_CPU_UPDATE_INTERVAL {
            self.sys.refresh_cpu_all();
            self.last_cpu_refresh = Instant::now();
            true
        } else {
            false
        }
    }

    pub fn snapshot(&self) -> HardwareInfo {
        HardwareInfo {
            cpu: extract_cpu(&self.sys),
            ram: extract_ram(&self.sys),
            swap: extract_swap(&self.sys),
            disks: extract_disks(&self.disks, &self.disk_io),
        }
    }

    pub fn collect(&mut self) -> (HardwareInfo, bool) {
        self.refresh_memory_and_disks();
        let cpu_updated = self.refresh_cpu_if_ready();
        (self.snapshot(), cpu_updated)
    }
}

#[allow(dead_code)]
pub fn collect_info() -> HardwareInfo {
    let collector = HardwareCollector::new();
    collector.snapshot()
}

fn extract_cpu(sys: &System) -> CpuInfo {
    let cpus = sys.cpus();
    let (name, manufacturer, frequency) = match cpus.first() {
        Some(first) => (
            first.brand().to_string(),
            first.vendor_id().to_string(),
            first.frequency(),
        ),
        None => ("Unknown CPU".to_string(), "Unknown".to_string(), 0),
    };

    let cores_usage = cpus
        .iter()
        .enumerate()
        .map(|(idx, cpu)| {
            let core_name = if cpu.name().is_empty() {
                format!("CPU {}", idx)
            } else {
                cpu.name().to_string()
            };

            CpuCoreInfo {
                name: core_name,
                usage_percent: cpu.cpu_usage().clamp(0.0, 100.0),
                frequency: cpu.frequency(),
            }
        })
        .collect();

    CpuInfo {
        name,
        manufacturer,
        frequency,
        cores: cpus.len(),
        usage_percent: sys.global_cpu_usage().clamp(0.0, 100.0),
        cores_usage,
    }
}

fn extract_ram(sys: &System) -> RamInfo {
    RamInfo {
        total: sys.total_memory(),
        used: sys.used_memory(),
        available: sys.available_memory(),
    }
}

fn extract_swap(sys: &System) -> SwapInfo {
    SwapInfo {
        total: sys.total_swap(),
        used: sys.used_swap(),
        free: sys.free_swap(),
    }
}

fn disk_key(name: &str, mount_point: &str) -> String {
    format!("{}\0{}", name, mount_point)
}

fn compute_rate(delta_bytes: u64, elapsed_secs: f64) -> f64 {
    if elapsed_secs > 0.0 && elapsed_secs.is_finite() {
        delta_bytes as f64 / elapsed_secs
    } else {
        0.0
    }
}

fn update_disk_io(cache: &mut HashMap<String, DiskIoState>, disks: &Disks, elapsed_secs: f64) {
    let mut next = HashMap::with_capacity(disks.len());
    for disk in disks {
        let name = disk.name().to_string_lossy();
        let mount = disk.mount_point().display().to_string();
        let key = disk_key(&name, &mount);
        let usage = disk.usage();
        let total_read = usage.total_read_bytes;
        let total_written = usage.total_written_bytes;

        let (read_speed, write_speed) = match cache.get(&key) {
            Some(prev) if elapsed_secs > 0.0 => (
                compute_rate(total_read.saturating_sub(prev.total_read), elapsed_secs),
                compute_rate(total_written.saturating_sub(prev.total_written), elapsed_secs),
            ),
            _ => (0.0, 0.0),
        };

        next.insert(
            key,
            DiskIoState {
                total_read,
                total_written,
                read_speed,
                write_speed,
            },
        );
    }
    *cache = next;
}

fn extract_disks(disks: &Disks, io_cache: &HashMap<String, DiskIoState>) -> Vec<DiskInfo> {
    let mut list: Vec<DiskInfo> = disks
        .iter()
        .map(|disk| {
            let total = disk.total_space();
            let available = disk.available_space();
            let used = total.saturating_sub(available);
            let name = disk.name().to_string_lossy().into_owned();
            let mount_point = disk.mount_point().display().to_string();
            let key = disk_key(&name, &mount_point);
            let (io_read_speed, io_write_speed, io_total_read, io_total_written) =
                match io_cache.get(&key) {
                    Some(st) => (
                        st.read_speed,
                        st.write_speed,
                        st.total_read,
                        st.total_written,
                    ),
                    None => (0.0, 0.0, 0, 0),
                };

            DiskInfo {
                name,
                mount_point,
                file_system: disk.file_system().to_string_lossy().into_owned(),
                total,
                used,
                available,
                io_read_speed,
                io_write_speed,
                io_total_read,
                io_total_written,
            }
        })
        .collect();
    list.sort_by(|a, b| {
        (a.mount_point != "/", a.mount_point.as_str(), a.name.as_str())
            .cmp(&(b.mount_point != "/", b.mount_point.as_str(), b.name.as_str()))
    });
    list
}

#[cfg(test)]
mod tests {
    use super::{collect_info, HardwareCollector};

    #[test]
    fn collects_hardware_swap_and_disks() {
        let info = collect_info();
        assert!(info.cpu.cores > 0);
        assert_eq!(info.cpu.cores_usage.len(), info.cpu.cores);
        assert!((0.0..=100.0).contains(&info.cpu.usage_percent));
        for core in &info.cpu.cores_usage {
            assert!(!core.name.is_empty());
            assert!((0.0..=100.0).contains(&core.usage_percent));
        }
        assert!(info.ram.total > 0);
        assert!(info.swap.used <= info.swap.total);
        for disk in &info.disks {
            assert_eq!(disk.used, disk.total.saturating_sub(disk.available));
            assert!(disk.io_read_speed.is_finite() && disk.io_read_speed >= 0.0);
            assert!(disk.io_write_speed.is_finite() && disk.io_write_speed >= 0.0);
        }
    }

    #[test]
    fn skips_cpu_refresh_before_minimum_interval() {
        let mut collector = HardwareCollector::new_deferred();
        let (_, cpu_updated) = collector.collect();
        assert!(!cpu_updated);
    }

    #[test]
    fn allows_cpu_refresh_after_minimum_interval() {
        let mut collector = HardwareCollector::new_deferred();
        std::thread::sleep(
            sysinfo::MINIMUM_CPU_UPDATE_INTERVAL + std::time::Duration::from_millis(30),
        );
        let (_, cpu_updated) = collector.collect();
        assert!(cpu_updated);
    }

    #[test]
    fn separates_memory_and_disks_refresh_from_cpu() {
        let mut collector = HardwareCollector::new_deferred();
        collector.refresh_memory_and_disks();
        let snap = collector.snapshot();
        assert!(snap.ram.total > 0);
        // CPU refresh timer was not reset or forced before minimum interval
        assert!(!collector.refresh_cpu_if_ready());
    }

    #[test]
    fn computes_disk_io_rate_safely() {
        assert_eq!(super::compute_rate(4096, 2.0), 2048.0);
        assert_eq!(super::compute_rate(4096, 0.0), 0.0);
    }
}
