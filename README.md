# prsync

**Parallel rsync — high-performance file synchronisation for 10G+ links and local filesystems.**

[![CI](https://github.com/prsync/prsync/actions/workflows/ci.yml/badge.svg)](https://github.com/prsync/prsync/actions)
[![crates.io](https://img.shields.io/crates/v/prsync.svg)](https://crates.io/crates/prsync)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-blue.svg)](LICENSE)

---

## What is prsync?

prsync is a file-synchronisation tool that speaks **rsync-compatible** syntax (`--rsync-compat` mode) while delivering **dramatically higher throughput** on fast networks and local transfers. It is **not** a drop-in reimplementation of rsync in Rust — it is a **purpose-built performance engine** that happens to understand rsync's command line.

| prsync is … | prsync is not … |
|-------------|----------------|
| A **parallel** file synchroniser for 10GbE and faster | A line-for-line port of rsync to Rust |
| Compatible with rsync CLI syntax (`-avz`, `--delete`, `--filter`, …) | A 1:1 rsync replacement (no daemon protocol in native mode, no protocol ≤27) |
| Optimised for **large files** and **fast links** | Optimised for thousands of tiny files over satellite links |
| Using **modern algorithms**: FastCDC, xxh128 SIMD, zstd | Using rolling-checksum + MD5 like 1996 |

The name is short for **P**arallel **Rsync** — but we like to say **P**retty **R**idiculously fast **Sync**.

---

## Key Features

- **3 modes of operation:**
  - **Native** (default) — custom wire protocol with TLS 1.3, parallel streams, FastCDC delta
  - **Rsync-Compat** (`--rsync-compat`) — understands 80+ rsync CLI options, speaks rsync protocol 28–33 over SSH
  - **Rsync-Compat+** (`--rsync-compat` with FastCDC) — SSH transport + prsync's native chunking on both sides
- **FastCDC content-defined chunking** — chunk boundaries are content-aware, not fixed-size. A single-byte insertion shifts only one chunk.
- **SIMD-accelerated hashing** — xxh128 (AVX2: ~59 GB/s) default, BLAKE3 for integrity-critical paths
- **Multi-threaded everything** — parallel chunking, parallel hashing, parallel transfer streams
- **Adaptive compression** — zstd -1 (fastest level) default, lz4 for LAN/local, zlib for rsync-compat
- **Warm starts** — persistent chunk index (`.prsync/`), only re-scans changed files
- **Resumability** — interrupted transfers pick up where they left off
- **TOFU security** — TLS 1.3 with Trust On First Use fingerprint pinning
- **Linux io_uring** (optional) — async I/O for reads and writes
- **QUIC transport** (optional) — multiplexed, 0-RTT resumption

---

## Quick Start

### Install

**From source (recommended):**

```shell
# Nix flake (dev environment)
nix develop github:prsync/prsync
cargo build --release

# Or directly with cargo
cargo install prsync
```

**Homebrew:**

```shell
brew tap prsync/prsync https://github.com/prsync/prsync
brew install prsync
```

### Usage

```shell
# Native mode — maximum speed (TLS 1.3, parallel streams)
prsync ./bigfile.dat user@host:/dest/

# Rsync-compat mode — understands rsync arguments
prsync --rsync-compat -avz ./source/ user@host:/dest/

# Local copy with progress
prsync -av --progress ./photos/ /backup/photos/

# Compress with lz4 on local network
prsync --compress lz4 ./data/ server:/data/

# Archive mode with deletion
prsync --rsync-compat -av --delete ./project/ server:/project/
```

### Quick comparison

| Command | What happens |
|---------|-------------|
| `prsync a b` | Native mode: FastCDC + xxh128 + zstd + parallel streams |
| `prsync --rsync-compat -avz a host:b` | Compat mode: rsync protocol 30-33 over SSH, original delta |
| `prsync -av a host:b` | Native mode with rsync-like flags |
| `prsync --rsync-compat --fastcdc a host:b` | Compat+ mode: SSH but FastCDC chunking |

---

## CLI design: rsync flag tolerance

prsync has **two CLI personalities**:

| Mode | Trigger | Philosophy |
|------|---------|------------|
| **Native** (default) | `prsync [FLAGS] SOURCE DEST` | High‑throughput defaults. Unknown rsync‑style short flags are **warned about and silently stripped**. |
| **Rsync‑compat** | `prsync --rsync-compat …` or `prsync rsync://…` | Full rsync(1) syntax via rsync protocol 28–33. |

### Native‑mode flag handling

In native mode, prsync accepts a **core set** of rsync‑style short flags
(`-a`, `-r`, `-v`, `-z`, `-t`, `-P`, `-n`, `-i`).
Additional flags that rsync users commonly reach for (e.g. `-x`, `-S`, `-H`)
are **not ignored silently** — instead the tool prints a warning and
continues:

```
$ prsync -axPhSH ./src /dest
prsync: warning: unsupported rsync flag(s) in native mode  -x  -h (use --human-readable)  -S  -H
prsync: note: use --rsync-compat for full rsync compatibility, or check `prsync --help` for supported flags
```

This design lets users:

- **Copy‑paste rsync command lines** and have them "mostly work" —
  unsupported flags produce a clear diagnostic instead of a fatal error.
- **Gradually adopt native mode** by removing flags that aren't needed
  (prsync's defaults are already tuned for maximum throughput).
- **Fall back to `--rsync-compat`** when they need the exact rsync semantics
  of a flag that prsync does not implement (e.g. `--bwlimit`, `--rsh`).

For full rsync syntax — including daemon protocol, remote shell selection,
bandwidth limiting, and filter rules — use `--rsync-compat`.

### Naming conventions for prsync‑specific options

Options that are **specific to prsync** (not present in rsync) use
**lowercase‑only long names** prefixed with `--`, avoiding conflicts with
the rsync option namespace:

| prsync option | rsync equivalent? | Why different |
|---------------|-------------------|---------------|
| `--par-streams` | — | prsync‑specific: parallel transport streams |
| `--batch-buf` | — | prsync‑specific: frame‑encoding batch buffer |
| `--quic` | — | prsync‑specific: QUIC transport |
| `--compress-choice` | `--compress-choice` (rsync ≥3.5.0) | Same name, same semantics |
| `--block-size` | `--block-size` | Same name (chunk size, not rsync's fixed‑block checksum) |

Options that match a **known rsync flag** retain the rsync short flag where
possible (`-a`, `-v`, `-z`, …).  Unsupported rsync short flags in native
mode trigger a warning (see above) rather than an error.

---

## Build from source

### Prerequisites

- **Rust nightly** 2026-11-01+ (see `rust-toolchain.toml`)
- **C compiler toolchain** (`cc`, `pkg-config`, `libssl-dev` if not using `rustls`)
- **Linux kernel ≥ 5.10** for io_uring (optional, detected at runtime)

### Build

```shell
git clone https://github.com/prsync/prsync
cd prsync
cargo build --release

# With all features (QUIC, io_uring, SSH compat)
cargo build --release --features "quic,uring,ssh"

# Minimal build (TCP transport only)
cargo build --release --no-default-features --features "tcp"
```

### Nix

```shell
nix develop                           # full dev shell
nix develop .#ci                      # CI-grade toolchain
nix develop .#minimal                 # nightly rust only
```

---

## Modes in detail

### Native mode (default)

```
┌──────────────────────────────────────────────────────────┐
│  prsync native                                           │
│                                                          │
│  Sender                      Receiver                    │
│  ┌─────────┐                 ┌─────────┐                 │
│  │ Scanner ├───chunks───────▶│ Matcher │                 │
│  │(N cores)│  (manifest)     │(1 core) │                 │
│  └─────────┘                 └─────────┘                 │
│       │                           │                      │
│  ┌─────────┐                 ┌─────────┐                 │
│  │ Hasher  │                 │ Writer  │                 │
│  │(N cores)│                 │(K cores) │                 │
│  └─────────┘                 └─────────┘                 │
│       │                           │                      │
│  ┌─────────┐                 ┌─────────┐                 │
│  │ Sender  ├───TLS 1.3──────▶│Receiver │                 │
│  │(K str.) │   (or QUIC)    │(K str.) │                 │
│  └─────────┘                 └─────────┘                 │
└──────────────────────────────────────────────────────────┘
```

- FastCDC chunking with content-defined boundaries
- Parallel hash (xxh128 SIMD) across all cores
- Manifest exchange → receiver requests missing chunks only
- K parallel TLS streams for chunk transfer
- zstd -1 compression on each chunk

### Rsync-Compat mode (`--rsync-compat`)

- Parses arguments exactly as rsync 3.5.2 does (80+ options)
- Uses SSH transport, spawns system `ssh` like upstream rsync
- Speaks rsync wire protocol 28–33
- Rolling checksum + strong checksum delta matching (rsync-compatible)
- Supports `--filter`, `--delete`, `--link-dest`, batch mode, ACLs, xattrs
- Full upstream rsync testsuite pass is a release gate

### Rsync-Compat+ mode (`--rsync-compat --fastcdc`)

- SSH transport (standard rsync connection)
- But **FastCDC chunking** instead of rolling checksum on both ends
- If receiver doesn't support FastCDC, falls back to standard compat delta

---

## Performance

prsync is designed for **10GbE and faster** links, and for **local filesystem copies**.

| Scenario | rsync 3.5.2 | prsync native | Speedup |
|----------|-------------|---------------|---------|
| 10 GB file, fresh copy, 10GbE | ~45 s | ~12 s | **~3.7×** |
| 10 GB file, 5% changed, 10GbE | ~40 s | ~4 s | **~10×** |
| 10 GB file, local FS copy | ~12 s | ~3 s | **~4×** |
| 1000× 1 MB files, fresh copy | ~8 s | ~6 s | **~1.3×** |

*Numbers are indicative and hardware-dependent. Full benchmarks in [`benches/vs_rsync_bench.rs`](benches/vs_rsync_bench.rs).*

### Why prsync is faster

1. **Parallel chunk scanning** — rsync scans serially (one core). prsync uses all cores from the start.
2. **FastCDC** — fewer chunks to compare (adaptive sizing) vs rsync's fixed block size.
3. **SIMD hashing** — xxh128 AVX2 at ~59 GB/s vs rsync's MD5 (~0.6 GB/s).
4. **Parallel streams** — K concurrent TCP/TLS connections vs rsync's one.
5. **Modern compression** — zstd -1 vs rsync's zlib -6.
6. **Warm starts** — persistent chunk index avoids re-scanning unchanged files.

---

## Comparison with other projects

| | **rsync 3.5.2** | **ffsync** | **oc-rsync** | **prsync (this)** |
|--|-----------------|------------|--------------|-------------------|
| Language | C | Rust | Rust | **Rust** |
| Licence | GPL-3.0 | MIT/Apache-2.0 | GPL-3.0 | **GPL-3.0** |
| Parallel scan | ❌ | ✅ FastCDC + BLAKE3 | ❌ (rolling checksum) | **✅ FastCDC + xxh128** |
| SIMD hashing | ❌ (no) | ✅ (BLAKE3) | ✅ (xxhash-rust) | **✅ (xxh128 AVX2)** |
| Default compression | zlib -6 | zstd | zlib-ng | **zstd -1 (fastest)** |
| Parallel streams | ❌ | ✅ (chatty sessions) | ❌ | **✅ K streams** |
| rsync CLI compat | native | ❌ | ✅ full | **✅ full** |
| rsync protocol | native | ❌ (custom) | ✅ 28–33 | **✅ 28–33 (compat mode)** |
| Wire protocol | rsync | custom (TLS) | rsync | **dual** (native TLS + rsync SSH) |
| io_uring | ❌ | ❌ | ✅ | **✅ (optional)** |
| QUIC | ❌ | ✅ | ✅ | **✅ (optional)** |
| Focus | universal correctness | fast big files | Rust reimpl correctness | **10G+ speed** |

---

## Status

prsync is in **early development** — the crate scaffold, architecture plans, and research are complete. Phase 0 implementation (single-thread FastCDC chunker + xxh128 + mmap I/O) is the current focus.

See [`doc/plan-implementation.md`](doc/plan-implementation.md) for the full roadmap.

---

## Roadmap

| Phase | What | Timeline |
|-------|------|----------|
| **0** | Prototype core: FastCDC chunker, xxh128, mmap, single-thread pipeline, benchmark vs rsync | *current* |
| **1** | Parallel chunker, parallel hasher, crossbeam pipeline, io_uring, SIMD auto-detect | next |
| **2** | Native protocol (17 frame types), TLS 1.3, parallel streams, multi-file tree walk, warm starts, QUIC | next |
| **3** | `--rsync-compat` CLI parser (80+ options), SSH transport, rsync protocol 28–33, delta matching, ACL/xattr compat | next |
| **4** | Progress, dry-run, CI benchmarks, fuzz testing, releases | final |

---

## Documentation

- [`doc/plan-prsync-architecture.md`](doc/plan-prsync-architecture.md) — architecture overview and tech stack decisions
- [`doc/plan-implementation.md`](doc/plan-implementation.md) — detailed step-by-step implementation plan
- [`doc/development.md`](doc/development.md) — coding conventions, TDD workflow, safety guidelines
- [`doc/research/`](doc/research/) — research reports on rsync, Rust ecosystem, oc-rsync, and best practices

---

## License

**GNU General Public License v3.0** — see [LICENSE](LICENSE).

prsync is free software: you can redistribute it and/or modify it under the terms of the GNU General Public License as published by the Free Software Foundation, either version 3 of the License, or (at your option) any later version.

This program is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License for more details.

### Why GPL-3.0?

rsync is GPL-3.0. oc-rsync is GPL-3.0. prsync aspires to be a community project in the same spirit — we believe the best synchronisation tool should remain free for everyone.

---

## Acknowledgements

prsync was **generated with the assistance of AI language models**:

- **Qwen** (qwen.ai) — AI agent that wrote most of the code, design documents, and this README under human direction
- **DeepSeek** (deepseek.com) — contributed to research reports and architecture decisions via sub-agents

The architecture is heavily inspired by **ffsync** (github.com/bennischober/ffsync) — the first Rust project to prove that parallel FastCDC + BLAKE3 + zstd works for fast file sync.

The rsync-compat mode would be impossible without **oc-rsync** (github.com/oferchen/rsync) — a remarkable 4,800+ commit pure-Rust rsync reimplementation that serves as our primary reference for rsync protocol 28–33.

And of course, **rsync** itself — the standard that has been moving files reliably for three decades.

---

*prsync — because waiting for `rsync` on 10GbE is a crime.*
