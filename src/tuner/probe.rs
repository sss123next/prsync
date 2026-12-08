//! Single-connection throughput probe.
//!
//! Opens a local loopback TCP connection, transfers a small amount
//! of data, and measures the achievable throughput.  This gives a
//! baseline for one connection on the current hardware.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Instant;

use anyhow::Result;

/// Probe single-connection TCP throughput in Mbps.
///
/// Creates a loopback TCP connection, sends `probe_size` bytes,
/// and measures the throughput.  Runs 3 iterations and returns
/// the median value.
pub fn probe_single_throughput() -> Option<f64> {
    let probe_size: u64 = 64 * 1024 * 1024; // 64 MiB

    let mut results = Vec::with_capacity(3);
    for _ in 0..3 {
        match probe_once(probe_size) {
            Ok(mbps) => results.push(mbps),
            Err(e) => {
                eprintln!("prsync: probe iteration failed: {e}");
            }
        }
    }

    if results.is_empty() {
        return None;
    }

    // Return median
    results.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some(results[results.len() / 2])
}

/// Run a single probe: send `size` bytes over loopback TCP.
fn probe_once(size: u64) -> Result<f64> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;

    // Generate a chunk of deterministic data
    let data = generate_probe_data(size);

    let sender_handle = std::thread::spawn(move || {
        let mut stream = TcpStream::connect(addr)?;
        stream.set_nodelay(true)?;
        let t0 = Instant::now();
        stream.write_all(&data)?;
        stream.flush()?;
        let elapsed = t0.elapsed();
        // Wait for receiver to finish
        let _ = stream.read(&mut [0u8; 1]);
        Ok::<_, anyhow::Error>((data.len() as u64, elapsed))
    });

    let (mut stream, _) = listener.accept()?;
    stream.set_nodelay(true)?;

    // Read all data
    let mut buf = vec![0u8; 65536];
    let mut total_read = 0u64;
    let t0 = Instant::now();
    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total_read += n as u64;
    }
    let recv_elapsed = t0.elapsed();

    // Signal sender
    let _ = stream.write_all(&[0u8]);

    let (_sent, send_elapsed) = sender_handle.join().expect("sender panicked")?;

    // Use the slower of send/recv as the actual time
    let elapsed = send_elapsed.max(recv_elapsed);

    let mbps = if elapsed.as_secs_f64() > 0.0 {
        total_read as f64 / elapsed.as_secs_f64() / 1_048_576.0
    } else {
        0.0
    };

    Ok(mbps)
}

/// Generate deterministic probe data.
fn generate_probe_data(size: u64) -> Vec<u8> {
    let mut data = Vec::with_capacity(size as usize);
    let mut state: u64 = 42;
    for _ in 0..size {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        data.push((state >> 40) as u8);
    }
    data
}
