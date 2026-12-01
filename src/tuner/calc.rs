//! Optimal parallel connections calculation.
//!
//! Derives the number of parallel connections needed to saturate a
//! link given:
//!
//! - `single_speed` — measured throughput of one connection (Mbps)
//! - `link_speed` — target link speed (Mbps)
//! - `cpu_cores` — available CPU cores
//!
//! Formula:
//! - Target per connection = single_speed × headroom_factor
//! - Required = ceil(link_speed / target_per_connection)
//! - Clamped to [1, min(cpu_cores × 2, 32)]

/// Calculate the optimal number of parallel connections.
///
/// # Arguments
///
/// * `single_speed` — measured throughput of one connection in Mbps.
/// * `link_speed` — target link speed in Mbps.
/// * `cpu_cores` — number of available CPU cores.
///
/// # Returns
///
/// Recommended number of parallel connections (at least 1).
pub fn calc_optimal_connections(single_speed: f64, link_speed: f64, cpu_cores: usize) -> usize {
    // Headroom: assume we can achieve 80% of the single-connection probe
    // (the probe is loopback which is always faster than real network)
    let headroom_factor: f64 = 0.8;
    let effective_per_connection = single_speed * headroom_factor;

    if effective_per_connection <= 0.0 {
        return 1;
    }

    // How many connections to saturate the link?
    let required = (link_speed / effective_per_connection).ceil() as usize;

    // Clamp to reasonable bounds
    let max_connections = (cpu_cores * 2).min(32);
    let clamped = required.max(1).min(max_connections);

    eprintln!(
        "prsync: calc: {:.0} Mbps link / ({:.0} Mbps × 0.8) = {} connections (clamped to [1, {}])",
        link_speed, single_speed, required, max_connections,
    );

    clamped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_basic_calculation() {
        // 10 Gbps link, 2 Gbps per connection, 8 cores
        let n = calc_optimal_connections(2000.0, 10000.0, 8);
        assert_eq!(n, 7); // ceil(10000 / (2000 * 0.8)) = ceil(6.25) = 7

        // Should be clamped to max (8*2=16)
        assert!(n <= 16);
    }

    #[test]
    fn test_single_core_low_speed() {
        // 1 Gbps link, 100 Mbps per connection, 4 cores
        let n = calc_optimal_connections(100.0, 1000.0, 4);
        // ceil(1000 / (100 * 0.8)) = ceil(12.5) = 13,
        // but clamped to 4*2=8
        assert_eq!(n, 8);
    }

    #[test]
    fn test_zero_speed() {
        let n = calc_optimal_connections(0.0, 1000.0, 4);
        assert_eq!(n, 1);
    }

    #[test]
    fn test_fast_single_connection() {
        // Single connection already exceeds link speed
        let n = calc_optimal_connections(10000.0, 1000.0, 8);
        assert_eq!(n, 1); // one connection is enough
    }

    #[test]
    fn test_min_connections() {
        let n = calc_optimal_connections(1000.0, 1.0, 1);
        assert_eq!(n, 1); // at least 1
    }

    #[test]
    fn test_many_cores() {
        // 128 cores, very fast link, moderate per-connection speed
        let n = calc_optimal_connections(500.0, 40000.0, 128);
        // ceil(40000 / (500 * 0.8)) = ceil(100) = 100
        // clamped to min(128*2, 32) = 32
        assert_eq!(n, 32);
    }
}
