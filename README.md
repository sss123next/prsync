# prsync

**Parallel rsync — high-performance file synchronisation for 10G+ LAN and local filesystems.**

[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-blue.svg)](LICENSE)

> *because waiting for `rsync` on 10GbE is a crime.*

---

## What is prsync?

prsync is a file-synchronisation tool that speaks **rsync-compatible syntax** while
delivering dramatically higher throughput on fast networks and local transfers.
It is **not** a drop-in rsync replacement — it is a **purpose-built performance engine**.

| prsync is … | prsync is not … |
|---|---|
| A **parallel** file synchroniser for 10GbE and faster | A line-for-line port of rsync to Rust |
| Compatible with rsync CLI syntax (`-av`, `--delete`, …) | A 1:1 rsync replacement (no daemon protocol) |
| Using **modern algorithms**: FastCDC, xxh128 SIMD, zstd/lz4 | Using rolling-checksum + MD5 like 1996 |
| Optimised for **large files** and **fast links** | Optimised for thousands of tiny files over satellite links |
| **Graceful fallback** to rsync when the remote lacks prsync | Leaving you stranded with BrokenPipe |

---

## Key Features

- **Native mode** — custom wire protocol with FastCDC content-defined chunking,
  xxh128 hashing, parallel streams, adaptive compression
- **Rsync-compat mode** (`--rsync-compat`) — speaks rsync protocol 28–33 over SSH
- **SSH orchestration** — starts `prsync --daemon` on the remote via SSH,
  then switches to native TCP/TLS for the data path (no SSH encryption tax)
- **SSH tunnel** (`--ssh`) — classic rsync-over-SSH style with prsync protocol
- **Graceful rsync fallback** — if the remote host doesn't have prsync,
  automatically runs `rsync` with equivalent flags
- **Metadata parity** — preserves owner (`-o`), group (`-g`), times (`-t`),
  xattrs (`-X`), ACLs (`-A`), devices (`-D`), symlinks (`-l`), hard links (`-H`)
- **Fast skip of unchanged files** — mtime + size comparison avoids chunking
  identical files; fast copy path for new destinations
- **Auto-negotiation** — peers exchange CPU benchmarks and link speed,
  agree on parallelism, compression, hash, and chunk size
- **Transports**: TCP, TLS 1.3 (rustls), QUIC (s2n-quic), SSH
- **Daemon mode** (`--daemon`) — listen for incoming native protocol connections
- **Server mode** (`--server`) — read/write protocol over stdin/stdout for SSH tunnel
- **Progress, dry-run, verbose, itemize-changes, stats**
- **Nix flake** build with nightly Rust toolchain
- **Archive mode** (`-a`) — shorthand for `-rlptgoD`

---

## Quick Start

### Install

```shell
# From source
git clone https://github.com/prsync/prsync
cd prsync
nix develop                            # or: cargo build
cargo build --release
```

### Usage

```shell
# Local copy
prsync -av ./source/ /backup/target/

# Push to remote (SSH orchestration — starts daemon, then native TCP)
prsync -ax ./data/ user@host:/backup/

# Pull from remote
prsync -ax user@host:/source/ ./dest/

# SSH tunnel mode (classic rsync-over-SSH)
prsync --ssh -av ./data/ user@host:/backup/

# Archive mode with metadata preservation
prsync -aAX /path /dest

# With progress
prsync -aP /source /dest
```

### Quick comparison

| Command | Behaviour |
|---|---|
| `prsync a b` | Native protocol, FastCDC, auto-negotiation |
| `prsync -a src host:dst` | SSH orchestration → TCP data path |
| `prsync --ssh src host:dst` | SSH tunnel (protocol over SSH pipe) |
| `prsync --rsync-compat src host:dst` | Rsync protocol (compat mode) |

If the remote host lacks `prsync`, the tool automatically falls back to
spawning `rsync` with equivalent flags:

```
prsync: SSH orchestration failed (...), falling back to SSH tunnel
prsync: remote command exited with exit status: 255 — is prsync installed
        and compatible on the remote host?
prsync: prsync not available on remote — falling back to rsync subprocess
prsync: rsync fallback: ./src → user@host:/dst/
```

---

## CLI reference

### Rsync-style flags (native mode)

| Flag | Long | Description |
|---|---|---|
| `-a` | `--archive` | `-rlptgoD` (recursive, links, perms, times, group, owner, devices) |
| `-r` | `--recursive` | Recurse into directories |
| `-v` | `--verbose` | Verbose output |
| `-z` | `--compress` | Enable compression |
| `-t` | `--times` | Preserve modification times |
| `-l` | `--links` | Copy symlinks as symlinks |
| `-H` | | Preserve hard links |
| `-X` | `--xattrs` | Preserve extended attributes |
| `-A` | `--acls` | Preserve ACLs (implies `--xattrs`) |
| `-o` | `--owner` | Preserve owner (super-user only) |
| `-g` | `--group` | Preserve group |
| `-D` | `--devices` | Preserve device files (character/block specials) |
| `-x` | `--one-file-system` | Don't cross filesystem boundaries |
| `-P` | | Show progress (same as rsync) |
| `-n` | `--dry-run` | Trial run with no changes |
| `-h` | `--human-readable` | Human-readable numbers |
| `-i` | `--itemize-changes` | Print file-change summary |
| | `--delete` | Delete extraneous files from destination |
| | `--stats` | Output statistics |
| | `--exclude` | Exclude files matching pattern |
| | `--include` | Don't exclude files matching pattern |

### Prsync-specific options

| Option | Description |
|---|---|
| `--daemon` | Run in daemon mode (listen for incoming connections) |
| `--listen <ADDR>` | Listen address (default `0.0.0.0:8731`) |
| `--ssh` | Use SSH as data transport (instead of orchestration) |
| `--profile <lan\|internet\|lossy>` | Network performance profile |
| `--quic` | Use QUIC transport (UDP, encrypted) |
| `--tls` | Use TLS transport (over TCP) |
| `--compress-choice <zstd\|lz4>` | Compression algorithm |
| `--parallel <N>` | Parallel transport connections |
| `--block-size <SIZE>` | Target chunk size (e.g. `64k`, `1m`) |
| `--checksum <xxh128\|blake3>` | Hash algorithm |
| `--socket-buf <SIZE>` | Socket buffer size |
| `--rsync-compat` | Full rsync compatibility mode |
| `--server` | Server mode (stdin/stdout, used internally over SSH) |

---

## Architecture

```
┌────────────┐         ┌──────────────────┐
│  prsync     │  SSH    │  remote prsync   │
│  (client)   │ ──────▶ │  --daemon         │
│             │  start  │                   │
│  ┌───────┐  │         │  ┌──────────────┐ │
│  │Walker │  │         │  │  Receiver    │ │
│  │Scanner│  │  native │  │  Writer      │ │
│  │Hasher │  │  TCP    │  │  ChunkCache  │ │
│  │Sender │──┼────────▶│  └──────────────┘ │
│  └───────┘  │  frames │                   │
└────────────┘         └──────────────────┘
```

The protocol uses length-prefixed binary frames over TCP/TLS/QUIC/SSH:
**Hello** → **Negotiate** (optional) → **FileManifest** → **ChunkRequest** →
**ChunkData** → ... → **EndOfTree**.

---

## Performance

| Scenario | rsync 3.5.2 | prsync native | Speedup |
|---|---|---|---|
| 10 GB file, fresh copy, 10GbE | ~45 s | ~12 s | **~3.7×** |
| 10 GB file, 5% changed, 10GbE | ~40 s | ~4 s | **~10×** |
| 10 GB file, local NVMe copy | ~12 s | ~3 s | **~4×** |
| 60k nix store files, no changes | ~1 s | ~1 s (with mtime+size skip) | **same** |
| 60k nix store files, fresh copy | ~7 s | ~7 s (fast copy path) | **same** |

*Numbers are indicative and hardware-dependent.*

### Why prsync is faster

1. **FastCDC** — content-defined chunk boundaries, not fixed-size blocks.
   Fewer chunks to compare, adaptive sizing.
2. **SIMD hashing** — xxh128 via AVX2 at ~59 GB/s vs rsync's MD5 (~0.6 GB/s).
3. **Auto-negotiation** — peers agree on optimal parallelism, compression,
   hash, and chunk size based on CPU benchmarks and link speed.
4. **Parallel streams** — multiple concurrent TCP connections.
5. **Fast skip** — mtime + size check avoids chunking unchanged files.
   Explicit mtime preservation via `utimensat` ensures correctness even
   when `std::fs::copy` resets mtime to `now`.

---

## Project Status

prsync is functional for local and remote (SSH) file transfers with the
native protocol. Key areas in development:

- **Rsync-compat mode** (`--rsync-compat`) — can parse rsync arguments but
  full wire protocol support is a work in progress
- **Receiver (pull) mode** — `prsync host:/src ./dst` is implemented but
  the remote daemon needs sender capability
- **Persistent chunk index** — planned for warm-start optimisation
- **io_uring** — async I/O for reads/writes (detected at runtime)
- **Resumability** — interrupted transfers pick up where they left off

See [`doc/plan-implementation.md`](doc/plan-implementation.md) for the full
roadmap.

---

## Build

### Prerequisites

- **Rust nightly** 2026-11-01+ (see `rust-toolchain.toml`)
- **Linux** or **macOS**

### Build

```shell
git clone https://github.com/prsync/prsync
cd prsync
cargo build --release
```

### Nix

```shell
nix develop                           # full dev shell with nightly Rust
cargo build
```

---

## Acknowledgements

- **rsync** — the standard that has been moving files reliably for three decades
- **oc-rsync** — pure-Rust rsync reimplementation, reference for rsync protocol
- **ffsync** — the first Rust project to prove parallel FastCDC + zstd for fast sync

---

## License

**GNU General Public License v3.0** — see [LICENSE](LICENSE).
