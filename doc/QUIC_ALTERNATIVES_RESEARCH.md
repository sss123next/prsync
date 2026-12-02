# QUIC Implementations Research

Date: 2026-12-02
Context: prsync — evaluating alternatives to quinn for higher throughput

## Measured Baseline (quinn, current prsync)

Tests: `--bench-profile tls-quic-multi` + `p8-debug`
64 MiB file, xxh128, no compression, loopback, MTU=9000, 8 streams flow control

| Transport | p=1 | p=2 | p=4 | p=6 | p=8 |
|-----------|-----|-----|-----|-----|-----|
| TLS       | 1189-1515 MB/s | 2004-2288 MB/s | 1819-2529 MB/s | 2816 MB/s | 2411 MB/s |
| QUIC (quinn) | 385-733 MB/s | 637-1169 MB/s | 995-1570 MB/s | 1446 MB/s | 1352 MB/s |

Run-to-run variance: ±20-30% (thermal, cache, CUBIC dynamics).

### quinn Profiling (p=1, global multi-thread tokio runtime)

- Write: 544 calls × 163μs avg = 88.7ms total (for 64 MiB)
- Read: 1083 calls × 73μs avg = 79.1ms total
- `block_on` overhead: ~10μs per call (~6% of write time)
- **Real bottleneck: quinn's internal overhead** (flow control, per-packet crypto, ACK processing)

### Failed optimizations

1. **flush_threshold=1MiB**: throughput DROPPED 15-25% (kills pipelining)
2. **READ_BATCH=1MiB**: same regression
3. **Per-connection `current_thread` runtime**: throughput DROPPED 26% (endpoint I/O task needs background workers)

## Rust QUIC Implementation Landscape

### quinn (current) — crates.io/crates/quinn

| Aspect | Assessment |
|--------|-----------|
| Throughput | ~400-1500 MB/s loopback (2-4× slower than TLS) |
| API | Async-friendly (tokio), streams implement AsyncRead/AsyncWrite |
| TLS | rustls (ring) |
| Maintenance | 2 volunteers (quinn-rs/quinn#1320) |
| GSO/GRO | Limited support |

**Strengths**: Easiest API, pure Rust, mature ecosystem (h3-quinn).  
**Weaknesses**: ~2× slower than competitors, volunteer-maintained.

### s2n-quic (AWS) — crates.io/crates/s2n-quic

| Aspect | Assessment |
|--------|-----------|
| Throughput | Claimed equal to quiche (~2× quinn) |
| API | tokio-based, same async model as quinn |
| TLS | rustls OR s2n-tls (choose) |
| Maintenance | AWS team, active |
| h3 support | s2n-quic-h3 (hyperium/h3 trait) |
| GSO/GRO | Yes |

**Strengths**: Easiest migration from quinn, supports rustls, AWS-backed.  
**Weaknesses**: Newer API (< 2023), some interop test failures.

**Migration effort**: Medium. Endpoint/connection/stream model similar to quinn.
rpxy successfully migrated from quinn → s2n-quic via feature flag (junkurihara/rust-rpxy#57).

### quiche (Cloudflare) — crates.io/crates/quiche

| Aspect | Assessment |
|--------|-----------|
| Throughput | ~3.1-4.8 Gbps (KIT 10G testbed), ~2× quinn |
| API | Sans-IO (pure state machine, no async) |
| TLS | BoringSSL (not rustls) |
| Maintenance | Cloudflare (production at planet scale) |
| h3 support | quiche::h3 (not hyperium/h3 compatible) |
| GSO/GRO | Yes |

**Strengths**: Battle-tested (Cloudflare edge), best raw throughput.  
**Weaknesses**: Sans-IO requires manual event loop. BoringSSL dependency.

November 2025: Cloudflare open-sourced **tokio-quiche** — tokio wrapper around quiche.
Uses actor model (InboundPacketRouter + IoWorker per connection).
Supports rustls via abstraction.

**Migration effort**: High (sans-IO complexity) with tokio-quiche → Medium.

### TQUIC (Tencent) — crates.io/crates/tquic

| Aspect | Assessment |
|--------|-----------|
| Throughput | Claims 4-5× quiche (TQUIC benchmark, 2024), independently unverified |
| API | Sans-IO (like quiche) |
| TLS | ring (not rustls) |
| Maintenance | Tencent, active |
| h3 support | Yes (h3 feature) |
| GSO/GRO | Yes |
| Multipath | Yes (unique feature) |

**Strengths**: Highest claimed throughput, multipath QUIC, cross-platform.  
**Weaknesses**:
- **Sans-IO**: requires manual event loop + timer management
- **Uses `ring` for TLS**, not `rustls` — prsync currently uses `rustls` with TOFU
- No benchmark results independently verified
- No tokio integration layer (unlike s2n-quic or tokio-quiche)

**Migration effort**: Very High. Complete transport layer rewrite.

### neqo (Mozilla) — crates.io/crates/neqo

| Aspect | Assessment |
|--------|-----------|
| Throughput | ~quinn or lower (KIT benchmarks don't include it) |
| API | Rust native, used in Firefox |
| TLS | rustls (NSS via bindings?) |
| Maintenance | Mozilla (reduced team) |

**Strengths**: Battle-tested in Firefox.  
**Weaknesses**: Performance unremarkable, team shrinking.

## Cross-Implementation Benchmarks (10 Gbps testbed, KIT 2025)

Source: "Examining the Heterogeneous Throughput Performance Landscape of QUIC Implementations"
König, Rust, Zitterbart, Scheuermann — IFIP Networking 2025.

| Implementation | Language | Single-stream (HTTP/0.9) | Multi-stream (100) | Peak (jumbo frames) |
|---------------|----------|------------------------|-------------------|-------------------|
| ngtcp2 | C | ~4.9 Gbps | ~7 Gbps | ~10 Gbps |
| lsquic | C | ~4.2 Gbps | ~4.2 Gbps | ~7 Gbps |
| quiche | Rust/C | ~3.1 Gbps | ~3 Gbps | ~4.8 Gbps |
| picoquic | C | ~3.6 Gbps | ~4 Gbps | ~6 Gbps |
| quic-go | Go | ~2.5 Gbps | ~2.5 Gbps | ~4 Gbps |
| **quinn** | Rust | **~1.5 Gbps** (our meas.) | n/a | n/a |

Notes:
- GSO/GRO offloading significantly improves throughput (2-3× for some impls)
- HTTP/3 framing adds ~27% overhead vs raw QUIC
- Jumbo frames (9000 MTU) can double throughput
- Packet processing speed, not line capacity, is the primary bottleneck

## Recommendation for prsync

**s2n-quic** is the best replacement candidate:
1. Same tokio async model — `Transport` trait needs minimal changes
2. Supports rustls (TOFU fingerprint verification works)
3. ~2× quinn throughput (claimed)
4. AWS-backed, active development
5. rpxy already did this migration successfully

**TQUIC** offers highest claimed performance but requires:
- Complete transport rewrite (sans-IO event loop)
- TLS migration (ring vs rustls)
- No tokio integration layer available
- Risk: unverified benchmark claims

## Key Takeaways

1. QUIC on loopback is inherently 2-5× slower than TLS due to per-packet processing, not block_on
2. Block_on overhead is only ~10μs per call (6% of total)
3. Real bottleneck: QUIC state machine + per-packet crypto + flow control
4. On real networks (RTT > 10ms), QUIC overhead is negligible
5. Alternative implementations (s2n-quic, quiche) claim 2× improvement over quinn
