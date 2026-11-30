//! Transport throughput benchmarks — TCP / TLS / QUIC over loopback.
//!
//! Manual measurement (non-criterion) since network I/O iterations
//! are too slow for criterion's statistical framework.
//!
//! Run: cargo bench --bench transport_bench

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use prsync::transfer::transport::Transport;

const DATA_SIZE: u64 = 64 << 20; // 64 MiB
const WARMUP: u32 = 3;
const SAMPLES: u32 = 5;

// ── Helpers ─────────────────────────────────────────────────────

fn generate_data(size: u64) -> Vec<u8> {
    let mut data = Vec::with_capacity(size as usize);
    let mut state: u64 = 42;
    for _ in 0..size {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        data.push((state >> 40) as u8);
    }
    data
}

fn generate_cert() -> (Vec<u8>, Vec<u8>) {
    let cert = rcgen::generate_simple_self_signed(vec!["prsync".into()]).unwrap();
    (cert.cert.pem().into_bytes(), cert.key_pair.serialize_pem().into_bytes())
}

fn read_all(mut t: impl Read) -> u64 {
    let mut buf = vec![0u8; 65536];
    let mut total = 0u64;
    loop {
        match t.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => total += n as u64,
            Err(_) => break,
        }
    }
    total
}

fn throughput_mbps(bytes: u64, elapsed: Duration) -> f64 {
    let secs = elapsed.as_secs_f64();
    if secs > 0.0 { bytes as f64 / secs / 1_048_576.0 } else { 0.0 }
}

// ── TCP measurement ─────────────────────────────────────────────

fn measure_tcp(data: &[u8]) -> f64 {
    let listener = Arc::new(TcpListener::bind("127.0.0.1:0").unwrap());
    let port = listener.local_addr().unwrap().port();
    let d = Arc::new(data.to_vec());

    // Warmup
    for _ in 0..WARMUP {
        let d = Arc::clone(&d);
        let l = Arc::clone(&listener);
        let s = thread::spawn(move || {
            if let Ok(stream) = l.incoming().next().unwrap() {
                let mut t = prsync::transfer::transport::tcp::TcpTransport::from_stream(stream);
                let _ = t.write_all(&d);
                let _ = t.flush();
            }
        });
        let conn = prsync::transfer::transport::tcp::TcpTransport::connect("127.0.0.1", port).unwrap();
        read_all(conn);
        s.join().unwrap();
    }

    // Measurement
    let start = Instant::now();
    for _ in 0..SAMPLES {
        let d = Arc::clone(&d);
        let l = Arc::clone(&listener);
        let s = thread::spawn(move || {
            if let Ok(stream) = l.incoming().next().unwrap() {
                let mut t = prsync::transfer::transport::tcp::TcpTransport::from_stream(stream);
                let _ = t.write_all(&d);
                let _ = t.flush();
            }
        });
        let conn = prsync::transfer::transport::tcp::TcpTransport::connect("127.0.0.1", port).unwrap();
        read_all(conn);
        s.join().unwrap();
    }
    let elapsed = start.elapsed();
    throughput_mbps(DATA_SIZE * SAMPLES as u64, elapsed)
}

// ── TLS measurement ─────────────────────────────────────────────

fn measure_tls(data: &[u8], cert: &[u8], key: &[u8]) -> f64 {
    let listener = Arc::new(TcpListener::bind("127.0.0.1:0").unwrap());
    let port = listener.local_addr().unwrap().port();
    let d = Arc::new(data.to_vec());
    let c_cert = cert.to_vec();
    let c_key = key.to_vec();

    for _ in 0..WARMUP {
        let d = Arc::clone(&d);
        let l = Arc::clone(&listener);
        let cert = c_cert.clone();
        let key = c_key.clone();
        let s = thread::spawn(move || {
            if let Ok(stream) = l.incoming().next().unwrap() {
                if let Ok(mut t) = prsync::transfer::transport::tls::accept_tls(stream, &cert, &key) {
                    let _ = t.write_all(&d);
                    let _ = t.flush();
                }
            }
        });
        let conn = prsync::transfer::transport::tls::TlsTransport::connect("127.0.0.1", port, None).unwrap();
        read_all(conn);
        s.join().unwrap();
    }

    let start = Instant::now();
    for _ in 0..SAMPLES {
        let d = Arc::clone(&d);
        let l = Arc::clone(&listener);
        let cert = c_cert.clone();
        let key = c_key.clone();
        let s = thread::spawn(move || {
            if let Ok(stream) = l.incoming().next().unwrap() {
                if let Ok(mut t) = prsync::transfer::transport::tls::accept_tls(stream, &cert, &key) {
                    let _ = t.write_all(&d);
                    let _ = t.flush();
                }
            }
        });
        let conn = prsync::transfer::transport::tls::TlsTransport::connect("127.0.0.1", port, None).unwrap();
        read_all(conn);
        s.join().unwrap();
    }
    let elapsed = start.elapsed();
    throughput_mbps(DATA_SIZE * SAMPLES as u64, elapsed)
}

// ── QUIC measurement ────────────────────────────────────────────

fn measure_quic(data: &[u8], cert: &[u8], key: &[u8]) -> f64 {
    let d = Arc::new(data.to_vec());
    let base_port: u16 = 19031;

    for _ in 0..WARMUP {
        let port = base_port;
        let d = Arc::clone(&d);
        let cert = cert.to_vec();
        let key = key.to_vec();
        let s = thread::spawn(move || {
            if let Ok(mut t) = prsync::transfer::transport::quic::accept_quic("127.0.0.1", port, &cert, &key) {
                let _ = t.write_all(&d);
                let _ = t.flush();
                t.close().ok();
            }
        });
        thread::sleep(Duration::from_millis(50));
        let conn = prsync::transfer::transport::quic::QuicTransport::connect("127.0.0.1", port, None).unwrap();
        read_all(conn);
        s.join().unwrap();
    }

    let start = Instant::now();
    for _ in 0..SAMPLES {
        let port = base_port;
        let d = Arc::clone(&d);
        let cert = cert.to_vec();
        let key = key.to_vec();
        let s = thread::spawn(move || {
            if let Ok(mut t) = prsync::transfer::transport::quic::accept_quic("127.0.0.1", port, &cert, &key) {
                let _ = t.write_all(&d);
                let _ = t.flush();
                t.close().ok();
            }
        });
        thread::sleep(Duration::from_millis(50));
        let conn = prsync::transfer::transport::quic::QuicTransport::connect("127.0.0.1", port, None).unwrap();
        read_all(conn);
        s.join().unwrap();
    }
    let elapsed = start.elapsed();
    throughput_mbps(DATA_SIZE * SAMPLES as u64, elapsed)
}

// ── Main ────────────────────────────────────────────────────────

fn main() {
    // Install rustls crypto provider (ring) for TLS/QUIC
    let _ = rustls::crypto::ring::default_provider().install_default();

    println!("═══ Transport Throughput Benchmark ═══");
    println!("Data size: {} MiB per transfer, {} samples", DATA_SIZE >> 20, SAMPLES);
    println!();

    let data = generate_data(DATA_SIZE);
    let (cert, key) = generate_cert();

    // TCP
    let tcp = measure_tcp(&data);
    println!("  TCP  loopback: {:.0} MB/s ({:.2} Gbps)", tcp, tcp * 8.0 / 1000.0);

    // TLS
    let tls = measure_tls(&data, &cert, &key);
    println!("  TLS  loopback: {:.0} MB/s ({:.2} Gbps)", tls, tls * 8.0 / 1000.0);

    // QUIC (try/catch — runtime threading is fragile in bench harness)
    let quic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        measure_quic(&data, &cert, &key)
    }));
    match quic {
        Ok(mbps) => println!("  QUIC loopback: {:.0} MB/s ({:.2} Gbps)", mbps, mbps * 8.0 / 1000.0),
        Err(_) => println!("  QUIC loopback: N/A (runtime threading limitation)"),
    }

    println!();
    println!("═══ Relative (TCP = 1.0) ═══");
    if tcp > 0.0 {
        println!("  TLS/TCP:  {:.2}×", tls / tcp);
    }
}
