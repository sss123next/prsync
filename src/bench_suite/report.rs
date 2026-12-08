//! Report generation — formats benchmark results as Markdown and JSON.

use std::io::Write;
use std::path::Path;

use anyhow::Result;
use serde::Serialize;

use crate::bench_suite::{bytes_human, BenchResult};

/// Standard report column format — avoids duplication for the transpose
/// variant used in the Markdown table.
fn result_row(r: &BenchResult) -> String {
    let err = if r.error.is_some() { " ⚠️" } else { "" };
    let wire = if r.n_runs > 1 {
        format!("{:.1} ± {:.1}", r.throughput_mbps, r.throughput_std_mbps)
    } else {
        format!("{:.1}", r.throughput_mbps)
    };
    let apparent = if r.n_runs > 1 {
        format!(
            "{:.1} ± {:.1}",
            r.apparent_throughput_mbps, r.apparent_throughput_std_mbps
        )
    } else {
        format!("{:.1}", r.apparent_throughput_mbps)
    };
    format!(
        "| {} | {} | {} | {} | {} MB/s | {} MB/s | {:.3}s |{}",
        r.compression_label(),
        r.hash_label(),
        r.config.parallel,
        bytes_human(r.config.file_size),
        wire,
        apparent,
        r.transfer_time.as_secs_f64(),
        err,
    )
}

/// Full set of benchmark results (all combinations).
#[derive(Debug, Clone, Serialize)]
pub struct BenchReport {
    /// Date/time of the benchmark run.
    pub date: String,
    /// Git commit hash.
    pub commit: String,
    /// System info (hostname, CPU, kernel).
    pub system: String,
    /// All individual benchmark results.
    pub results: Vec<BenchResult>,
}

impl BenchReport {
    /// Write a Markdown report to the given path (append mode).
    pub fn write_markdown(&self, path: &Path) -> Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .or_else(|_| std::fs::File::create(path))?;

        writeln!(file, "\n\n# Benchmark Report — {}", self.date)?;
        writeln!(file, "**Commit:** `{}`", self.commit)?;
        writeln!(file, "**System:** {}", self.system)?;
        writeln!(file)?;

        // Group by transport type
        let mut by_transport: std::collections::BTreeMap<&'static str, Vec<&BenchResult>> =
            std::collections::BTreeMap::new();
        for r in &self.results {
            by_transport.entry(r.transport_label()).or_default().push(r);
        }

        for (transport, results) in &by_transport {
            writeln!(file, "## {} Benchmarks", transport)?;
            writeln!(file)?;
            writeln!(file, "| Compression | Hash | Parallel | File Size | Wire Throughput | Apparent Throughput | Time |")?;
            writeln!(file, "|------------|------|----------|-----------|----------------|--------------------|------|")?;

            for r in results {
                writeln!(file, "{}", result_row(r))?;
            }
            writeln!(file)?;
        }

        Ok(())
    }

    /// Write a JSON report to the given path.
    pub fn write_json(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json)?;
        Ok(())
    }
}

/// Summary of best configuration for each category.
#[derive(Debug, Clone, Serialize)]
pub struct BestConfigs {
    pub fastest: BenchResult,
    pub best_compression_ratio: Option<BenchResult>,
    pub best_tcp: BenchResult,
    pub best_tls: Option<BenchResult>,
    pub best_quic: Option<BenchResult>,
    pub recommendations: Vec<String>,
}

impl BenchReport {
    /// Identify the best configurations from the results.
    pub fn best_configs(&self) -> BestConfigs {
        let mut bests = self
            .results
            .iter()
            .filter(|r| r.error.is_none())
            .collect::<Vec<_>>();
        bests.sort_by(|a, b| {
            b.throughput_mbps
                .partial_cmp(&a.throughput_mbps)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let fastest = bests.first().cloned().cloned().unwrap_or(
            // fallback empty result
            BenchResult {
                config: crate::bench_suite::BenchConfig {
                    transport: crate::transfer::transport::ConnType::Tcp,
                    compression: None,
                    hash: crate::hash::HashAlgo::Xxh128,
                    parallel: 1,
                    file_size: 0,
                    data_pattern: crate::bench_suite::DataPattern::Deterministic,
                },
                throughput_mbps: 0.0,
                throughput_gbps: 0.0,
                apparent_throughput_mbps: 0.0,
                apparent_throughput_gbps: 0.0,
                transfer_time: Default::default(),
                chunks_sent: 0,
                bytes_sent: 0,
                n_runs: 0,
                throughput_std_mbps: 0.0,
                apparent_throughput_std_mbps: 0.0,
                error: None,
            },
        );

        let best_tcp = self
            .results
            .iter()
            .filter(|r| {
                r.config.transport == crate::transfer::transport::ConnType::Tcp && r.error.is_none()
            })
            .max_by(|a, b| {
                a.throughput_mbps
                    .partial_cmp(&b.throughput_mbps)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .cloned()
            .unwrap_or(fastest.clone());

        let best_tls = self
            .results
            .iter()
            .filter(|r| {
                r.config.transport == crate::transfer::transport::ConnType::Tls && r.error.is_none()
            })
            .max_by(|a, b| {
                a.throughput_mbps
                    .partial_cmp(&b.throughput_mbps)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .cloned();

        let best_quic = self
            .results
            .iter()
            .filter(|r| {
                r.config.transport == crate::transfer::transport::ConnType::Quic
                    && r.error.is_none()
            })
            .max_by(|a, b| {
                a.throughput_mbps
                    .partial_cmp(&b.throughput_mbps)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .cloned();

        let mut recommendations = Vec::new();
        recommendations.push(format!(
            "Fastest overall: {} | {} | {} parallel | {:.1} MB/s",
            fastest.transport_label(),
            fastest.compression_label(),
            fastest.config.parallel,
            fastest.throughput_mbps,
        ));

        if let Some(ref tls) = best_tls {
            recommendations.push(format!(
                "Best TLS: {} | {} parallel | {:.1} MB/s",
                tls.compression_label(),
                tls.config.parallel,
                tls.throughput_mbps,
            ));
        }

        if let Some(ref quic) = best_quic {
            recommendations.push(format!(
                "Best QUIC: {} | {} parallel | {:.1} MB/s",
                quic.compression_label(),
                quic.config.parallel,
                quic.throughput_mbps,
            ));
        }

        BestConfigs {
            fastest,
            best_compression_ratio: None, // would need compression ratio data
            best_tcp,
            best_tls,
            best_quic,
            recommendations,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_empty_report() {
        let report = BenchReport {
            date: "test".into(),
            commit: "none".into(),
            system: "test".into(),
            results: vec![],
        };
        let dir = tempfile::tempdir().unwrap();
        let md_path = dir.path().join("report.md");
        let json_path = dir.path().join("report.json");

        report.write_markdown(&md_path).unwrap();
        report.write_json(&json_path).unwrap();

        assert!(md_path.exists());
        assert!(json_path.exists());
    }
}
