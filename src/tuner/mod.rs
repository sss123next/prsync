//! Auto-tuning engine — measures link speed, probes single-connection
//! throughput, and calculates the optimal number of parallel connections
//! to saturate the link.
//!
//! # Flow
//!
//! 1. **Detect link speed** — ethtool / sysfs / user override
//! 2. **Probe single connection** — short TCP transfer to measure
//!    real single-core throughput
//! 3. **Calculate parallelism** — derive optimal N from link speed,
//!    single-connection speed, and CPU cores

mod calc;
mod link_speed;
mod probe;

pub use calc::calc_optimal_connections;
pub use link_speed::detect_link_speed;
pub use probe::probe_single_throughput;

/// Result of the auto-tuning process.
#[derive(Debug, Clone)]
pub struct TuneResult {
    /// Detected link speed in Mbps.
    pub link_speed_mbps: f64,
    /// Measured single-connection throughput in Mbps.
    pub single_throughput_mbps: f64,
    /// Recommended number of parallel connections.
    pub recommended_parallel: usize,
    /// Number of available CPU cores.
    pub cpu_cores: usize,
    /// Whether the user explicitly overrode parallelism.
    pub user_override: bool,
}

/// Run the full tuning pipeline.
///
/// If `user_parallel` is `Some(n)`, returns that value directly
/// (user override).  Otherwise probes and calculates.
pub fn auto_tune(user_parallel: Option<usize>, target_speed_mbps: Option<f64>) -> TuneResult {
    let cpu_cores = num_cpus().max(1);

    if let Some(n) = user_parallel {
        return TuneResult {
            link_speed_mbps: target_speed_mbps.unwrap_or(0.0),
            single_throughput_mbps: 0.0,
            recommended_parallel: n,
            cpu_cores,
            user_override: true,
        };
    }

    // Detect link speed
    let link_speed = target_speed_mbps.unwrap_or_else(|| detect_link_speed().unwrap_or(1000.0));
    eprintln!("prsync: link speed: {:.0} Mbps", link_speed);

    // Probe single connection throughput
    let single_speed = probe_single_throughput().unwrap_or(link_speed.max(100.0));
    eprintln!(
        "prsync: single-connection throughput: {:.0} Mbps",
        single_speed
    );

    // Calculate optimal parallelism
    let recommended = calc_optimal_connections(single_speed, link_speed, cpu_cores);
    eprintln!(
        "prsync: recommended parallel connections: {} ({} CPU cores, {:.0} Mbps target)",
        recommended, cpu_cores, link_speed,
    );

    TuneResult {
        link_speed_mbps: link_speed,
        single_throughput_mbps: single_speed,
        recommended_parallel: recommended,
        cpu_cores,
        user_override: false,
    }
}

/// Get number of available CPU cores.
fn num_cpus() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
}
