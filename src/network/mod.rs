use std::collections::HashMap;
use std::net::IpAddr;
use std::time::Instant;

use sysinfo::Networks;

pub struct InterfaceInfo {
    pub name: String,
    pub mac_address: String,

    pub ip_addresses: Vec<String>,
    pub mtu: u64,

    pub received: u64,
    pub transmitted: u64,

    pub total_received: u64,
    pub total_transmitted: u64,

    pub download_speed: f64,
    pub upload_speed: f64,

    pub packets_received: u64,
    pub packets_transmitted: u64,

    pub errors_received: u64,
    pub errors_transmitted: u64,
}

pub struct NetworkInfo {
    pub interfaces: Vec<InterfaceInfo>,
}

pub struct NetworkCollector {
    networks: Networks,
    previous_totals: HashMap<String, (u64, u64)>,
    last_refresh: Instant,
}

impl NetworkCollector {
    pub fn new() -> Self {
        let networks = Networks::new_with_refreshed_list();
        let previous_totals = networks
            .iter()
            .map(|(name, data)| {
                (
                    name.to_string(),
                    (data.total_received(), data.total_transmitted()),
                )
            })
            .collect();

        Self {
            networks,
            previous_totals,
            last_refresh: Instant::now(),
        }
    }

    pub fn reset_baseline(&mut self) {
        self.networks.refresh(true);
        self.previous_totals = self
            .networks
            .iter()
            .map(|(name, data)| {
                (
                    name.to_string(),
                    (data.total_received(), data.total_transmitted()),
                )
            })
            .collect();
        self.last_refresh = Instant::now();
    }

    pub fn collect_with_status(&mut self) -> (NetworkInfo, bool) {
        self.networks.refresh(true);

        let now = Instant::now();
        let elapsed = now.duration_since(self.last_refresh).as_secs_f64();
        self.last_refresh = now;

        let mut next_totals = HashMap::with_capacity(self.networks.len());

        let interfaces = self
            .networks
            .iter()
            .map(|(name, data)| {
                let total_received = data.total_received();
                let total_transmitted = data.total_transmitted();

                let (received, transmitted) = match self.previous_totals.get(name.as_str()) {
                    Some(&(prev_rx, prev_tx)) => (
                        total_received.saturating_sub(prev_rx),
                        total_transmitted.saturating_sub(prev_tx),
                    ),
                    None => (0, 0),
                };

                next_totals.insert(name.to_string(), (total_received, total_transmitted));

                let ip_addresses = data
                    .ip_networks()
                    .iter()
                    .map(|ip| match ip.addr {
                        IpAddr::V4(_) => format!("IPv4: {}", ip),
                        IpAddr::V6(_) => format!("IPv6: {}", ip),
                    })
                    .collect();

                InterfaceInfo {
                    name: name.to_string(),
                    mac_address: data.mac_address().to_string(),

                    ip_addresses,
                    mtu: data.mtu(),

                    received,
                    transmitted,

                    total_received,
                    total_transmitted,

                    download_speed: compute_rate(received, elapsed),
                    upload_speed: compute_rate(transmitted, elapsed),

                    packets_received: data.total_packets_received(),
                    packets_transmitted: data.total_packets_transmitted(),

                    errors_received: data.total_errors_on_received(),
                    errors_transmitted: data.total_errors_on_transmitted(),
                }
            })
            .collect();

        self.previous_totals = next_totals;

        (NetworkInfo { interfaces }, elapsed > 0.0)
    }

    #[allow(dead_code)]
    pub fn collect(&mut self) -> NetworkInfo {
        self.collect_with_status().0
    }
}

fn compute_rate(delta_bytes: u64, elapsed_secs: f64) -> f64 {
    if elapsed_secs > 0.0 && elapsed_secs.is_finite() {
        delta_bytes as f64 / elapsed_secs
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::{compute_rate, NetworkCollector};

    #[test]
    fn collects_network_interfaces() {
        let mut collector = NetworkCollector::new();
        let info = collector.collect();
        for iface in &info.interfaces {
            assert!(!iface.name.is_empty());
            assert!(iface.download_speed >= 0.0);
            assert!(iface.upload_speed >= 0.0);
        }
    }

    #[test]
    fn computes_rate_from_cumulative_counter_delta() {
        let prev_total = 10_000_u64;
        let curr_total = 15_000_u64;
        let delta = curr_total.saturating_sub(prev_total);
        assert_eq!(compute_rate(delta, 2.0), 2_500.0);

        // Counter reset / wrap protection yields 0 instead of underflowing
        let reset_delta = 100_u64.saturating_sub(10_000_u64);
        assert_eq!(compute_rate(reset_delta, 1.0), 0.0);
        assert_eq!(compute_rate(5_000, 0.0), 0.0);
    }

    #[test]
    fn resets_baseline_cleanly() {
        let mut collector = NetworkCollector::new();
        std::thread::sleep(std::time::Duration::from_millis(20));
        collector.reset_baseline();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let (info, valid) = collector.collect_with_status();
        assert!(valid);
        for iface in &info.interfaces {
            assert!(iface.download_speed.is_finite() && iface.download_speed >= 0.0);
            assert!(iface.upload_speed.is_finite() && iface.upload_speed >= 0.0);
        }
    }
}
