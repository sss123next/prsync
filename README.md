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
| Compatible with rsync CLI syntax (`-av`, `--delete`, …) | A 1:1 rsync replacement (it does not speak the rsync *wire* protocol) |
| Using **modern algorithms**: MothCDC (MinCDC + caterpillar), xxh128 SIMD, zstd/lz4 | Using rolling-checksum + MD5 like 1996 |
| Optimised for **large files** and **fast links** | Optimised for thousands of tiny files over satellite links |
| **Graceful fallback** to rsync when the remote lacks prsync | Leaving you stranded with BrokenPipe |

---

## Key Features

- **Native mode** — custom wire protocol with MothCDC content-defined chunking,
  xxh128/blake3 hashing, parallel streams, adaptive compression
- **Rsync argument compatibility** (`--rsync-compat`) — parses an rsync command
  line (`rsync -avz --delete …`) and re-dispatches it to the native engine.
  The rsync *wire* protocol is not implemented — see
  [Project Status](#project-status)
- **SSH orchestration** — starts `prsync --daemon` on the remote via SSH,
  then switches to native TCP/TLS for the data path (no SSH encryption tax)
- **SSH tunnel** (`--ssh`) — prsync frames over an SSH pipe
- **Graceful rsync fallback** — if the remote host doesn't have prsync,
  automatically runs `rsync` with equivalent flags
- **Metadata** — permissions, times (`-t`), symlinks (`-l`), hard links (`-H`)
  and xattrs/ACLs (`-X`, `-A`) travel over the wire; owner and group (`-o`,
  `-g`) are applied on local syncs only. Exact matrix:
  [Metadata actually preserved](#metadata-actually-preserved)
- **Fast skip of unchanged files** — mtime + size comparison avoids chunking
  identical files; fast copy path for new destinations
- **Auto-negotiation** — peers exchange CPU benchmarks and link speed,
  agree on parallelism, compression, hash, and chunk size
- **Transports**: TCP, TLS 1.3 (rustls), QUIC (s2n-quic), SSH
- **Daemon mode** (`--daemon`) — listen for incoming native protocol connections
- **Server mode** (`--server`) — read/write protocol over stdin/stdout for SSH tunnel
- **Progress, dry-run, verbose, itemize-changes, stats**
- **Nix flake** build with nightly Rust toolchain
- **Archive mode** (`-a`) — shorthand for `-rlptgoD`; as in rsync, `-H` is
  **not** part of it

---

## Quick Start

### Install

```shell
# From source (dev shell, no install)
git clone https://github.com/prsync/prsync
cd prsync
nix develop                            # or: cargo build
cargo build --release
```

#### Installing the binary via a Nix profile

The flake exposes `packages.default` (`mainProgram = prsync`), so the built
binary can be installed into a user or system profile without a dev shell and
without touching `/nix/store` by hand. Requires flakes
(`nix.conf`: `experimental-features = nix command-line flakes`).

Use **`nix profile add`** — `install` is only a deprecated alias in current nix:

```shell
# Registry shorthand — no checkout, tracks the default branch of the repo
nix profile add github:sss123next/prsync            # → ~/.nix-profile/bin/prsync

# Pinned to an exact revision (reproducible; what you actually want for a sync tool)
nix profile add github:sss123next/prsync/<commit-sha>

# From a local checkout — pins exactly this tree, builds it as-is
cd prsync && nix profile add ./.#default

# Any flake-shaped source: git URL, tarball, bare path
nix profile add git+https://github.com/sss123next/prsync
nix profile add /home/me/src/prsync#default
```

`prsync` lands on `PATH` as soon as the profile is in it (`~/.profile` already
puts `$HOME/.nix-profile/bin` there; log out/in or `source ~/.profile`). Verify:

```shell
command -v prsync && prsync --version   # → 0.1.0, protocol v2 (MothCDC)
```

Profile management — the same commands for any flake package:

```shell
nix profile list                        # what is installed, with versions and refs
nix profile upgrade '.*'                # rebuild every entry from its own source ref
nix profile remove prsync               # uninstall one entry by name or position
nix profile history --profile ~/.nix-profile   # rollback points; `nix profile rollback` undoes the last change
```

System-wide (needs root, installs into `/run/current-system/sw/bin`, visible to
all users):

```shell
sudo nix profile add github:sss123next/prsync
# or from a checkout: sudo nix profile add ./.#default
```

> **Version skew is a hard failure, not a warning.** Chunk boundaries changed
> with the MothCDC migration, so protocol v1 (FastCDC) peers are rejected by a
> v2 daemon and vice versa — `src/daemon.rs` refuses the connection with an
> explicit "upgrade prsync on the remote host" message. Both ends of a transfer
> must run the same build; when in doubt, rebuild both from the same commit.

### Usage

```shell
# Local copy
prsync -av ./source/ /backup/target/

# Push to remote (SSH orchestration — starts daemon, then native TCP)
prsync -ax ./data/ user@host:/backup/

# Push straight to a listening daemon
prsync -ax ./data/ prsync://host:8731/backup/

# SSH tunnel mode (prsync frames over an SSH pipe)
prsync --ssh -av ./data/ user@host:/backup/

# Archive mode with metadata preservation
prsync -aAX /path /dest

# With progress
prsync -aP /source /dest
```

Pull (`prsync user@host:/source/ ./dest/`) works: the client announces itself
with the `pull` capability in its `Hello`, and the remote daemon serves its
own tree back (walk → dirs/metadata → only the chunks you lack). What is
allowed to leave the machine is decided by the **daemon's** flags
(`-l`/`-X`/`-H`, `--exclude`), never by the client's.

### Quick comparison

| Command | Behaviour |
|---|---|
| `prsync a b` | Native protocol, MothCDC, auto-negotiation |
| `prsync -a src host:dst` | SSH orchestration → TCP data path |
| `prsync --ssh src host:dst` | SSH tunnel (protocol over SSH pipe) |
| `prsync --rsync-compat src host:dst` | rsync-style argument parsing → native engine |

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
| `-A` | `--acls` | Preserve ACLs (POSIX ACLs ride the xattr channel) |
| `-o` | `--owner` | Preserve owner (super-user only, **local syncs only**) |
| `-g` | `--group` | Preserve group (**local syncs only**) |
| `-D` | `--devices` | Transfer character/block device nodes; also implies `--specials` (rsync: `-D` = `--devices --specials`) |
| | `--specials` | Transfer FIFOs (`-a`/`-D` imply it) |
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
| `--oneshot` | Daemon: exit after one connection |
| `--port <N>` | Port for the native protocol (default `8731`) |
| `--ssh` | Use SSH as data transport (instead of orchestration) |
| `--profile <lan\|internet\|lossy>` | Network performance profile (default `lan`) |
| `--tls` | Use TLS transport (over TCP) |
| `--quic` | Use QUIC transport (UDP, always encrypted) |
| `--quic-preset <fast\|gigabit\|internet>` | QUIC tuning preset (default `fast`) |
| `--quic-mtu` / `--quic-stream-window` / `--quic-conn-window` / `--quic-idle-timeout` | Individual QUIC overrides; defaults follow the preset |
| `--fingerprint <HEX>` | Pin the peer's TLS certificate fingerprint (TOFU) |
| `--socket-buf <SIZE>` | Socket send/receive buffer (e.g. `4m`) — honoured |
| `--parallel <N>` | Parallel **connections**; `0` = auto-tune from link speed and cores — honoured |
| `--target-speed <MBPS>` | Link speed hint used by `--parallel=0` auto-tuning |
| `--compress-choice <zstd\|lz4>` | Compression algorithm (default `lz4`) |
| `--compress-level <N>` | Compression level (default `3`) |
| `--checksum <xxh128\|blake3>` | **Hash algorithm** — not rsync's `-c` |
| `--block-size <SIZE>` | Target chunk size (e.g. `64k`, `1m`); see [caveats](#cli-knobs-that-currently-do-nothing) |
| `--batch-files <N>` | Max manifests per `BatchFileList` (default `1000`) — honoured |
| `--batch-memory <MiB>` | Manifest-memory budget per batch (default `256`) — honoured |
| `--exclude` / `--include` | Glob include/exclude (last matching pattern wins) |
| `--rsync-compat` | Parse the command line as rsync would, then run the native engine |
| `-V`, `--version` | Version |
| `--bench-server` / `--bench-client <ADDR>` / `--bench-size` / `--bench-compress` / `--bench-hash` | Transport micro-benchmark harness |
| `--bench-suite` / `--bench-profile <NAME>` / `--bench-runs <N>` / `--bench-validate` | Matrix benchmark + roundtrip validation (appends `bench_report.md`) |

Hidden, mostly for rsync parity and internal use: `--server` (protocol over
stdin/stdout, spawned by SSH orchestration), `--dest` (explicit destination for
daemon/server mode), `--sparse`, `--checksum-skip`, and a `--no-*` negation for
nearly every switch (`--no-compress`, `--no-times`, …) which overrides both the
explicit flag and the profile default.

### CLI knobs that currently do nothing

Honesty section — these parse, appear in `--help`, and are never consulted by
the transfer path:

| Option | Reality |
|---|---|
| `--threads <N>` | No scan/hash thread pool is sized from it |
| `--par-streams <N>` | No multi-stream transport is opened; use `--parallel` for multiple connections |
| `--batch-buf <SIZE>` | Batch buffer comes from the profile/frame limits, not from this value |
| `--checksum-skip` | The rsync `-c` equivalent; change detection is always mtime + size |
| `--block-size <SIZE>` | Only used when no chunk size was negotiated — with auto-negotiation on (the default) the negotiated value wins, and it is echoed to the peer in every `FileManifest` |

### Metadata actually preserved

A `FileManifest` carries `path`, `size`, `mtime`, `mode`, `chunk_target`, the
chunk hash list and an xattr list. Nothing else — no uid, no gid, no device
numbers. Hence:

| What | Local `prsync SRC DST` | Over the wire (push / daemon) |
|---|---|---|
| mtime (`-t`) | ✅ `utimensat` | ✅ `utimensat` |
| permissions | ✅ from `mode` | ✅ from `mode` |
| symlinks (`-l`, `-a`) | ✅ | ✅ `Symlink` frames |
| hard links (`-H`) | ✅ | ✅ targets flushed before `EndOfTree` |
| xattrs / ACLs (`-X`, `-A`) | ✅ | ✅ POSIX ACLs ride `system.posix_acl_*`; the receiving filesystem must support them |
| owner / group (`-o`, `-g`) | ✅ `chown`, needs privilege | ❌ not on the wire |
| special files (`-D`, `--specials`) | ✅ `mknod`/`mkfifo` | ✅ `SpecialFile` frames; device nodes need `CAP_MKNOD` on the receiver, FIFOs need none |
| empty directories | ✅ `DirEntry` | ✅ `DirEntry` frames; mode/mtime applied after the whole tree |

`-D` (rsync's `-D` ≡ `--devices --specials`, and `-a` implies `-D`) makes the
walker enumerate character/block devices (`-D`) and FIFOs (`--specials`);
each travels as a `SpecialFile` frame (tag `0x1A`: kind + permission bits +
mtime + `st_rdev`) and is recreated on the receiver with `mknod`/`mkfifo`,
chmod-past-umask and `utimensat`.  Sockets are never transferred, and a
receiver without `CAP_MKNOD` reports a warning per device node instead of
failing the sync.  Every directory the walker descends into is announced
with a `DirEntry` frame (tag `0x0E`, path + mode + mtime); the receiver
creates it immediately but defers its mode and mtime until the tree is
complete — children written afterwards would refresh the parent's mtime.

Compression is **off** for the default `lan` profile and **on** for `internet`
and `lossy`; `-z` / `--no-compress` decide explicitly and win either way.

### Trust model

The native protocol has **no authentication** — by design, it assumes a trusted
network. Any peer that can reach the listen port can write anywhere the
daemon's `--dest` root allows (peer paths are still jail-checked: `..`,
absolute and `~` components are refused before any filesystem call, see
`src/transfer/proto/security.rs`). For untrusted networks use `--tls` together
with `--fingerprint`, or `--ssh`.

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
│  │Hasher │  │  TCP    │  │  Checkpoint  │ │
│  │Sender │──┼────────▶│  └──────────────┘ │
│  └───────┘  │  frames │                   │
└────────────┘         └──────────────────┘
```

The protocol uses length-prefixed binary frames over TCP/TLS/QUIC/SSH:
**Hello** → **Negotiate** (optional) → **FileManifest** → **ChunkRequest** →
**ChunkData** → ... → **EndOfTree**.

---

## Performance

> **These numbers are targets, not measurements.** They were not reproduced on
> the machine this README was last updated on, and `bench_report.md` — the only
> report generated from this tree — measures the `--bench-suite` harness, not
> these scenarios. Treat the table as a design goal until you run it yourself
> with `--bench-suite --bench-validate`.

| Scenario (target) | rsync 3.5.2 | prsync native | Speedup |
|---|---|---|---|
| 10 GB file, fresh copy, 10GbE | ~45 s | ~12 s | **~3.7×** |
| 10 GB file, 5% changed, 10GbE | ~40 s | ~4 s | **~10×** |
| 10 GB file, local NVMe copy | ~12 s | ~3 s | **~4×** |
| 60k nix store files, no changes | ~1 s | ~1 s (with mtime+size skip) | **same** |
| 60k nix store files, fresh copy | ~7 s | ~7 s (fast copy path) | **same** |

### Why prsync is faster

1. **MothCDC** — content-defined chunk boundaries (MinCDC + caterpillar
   coalescing), not fixed-size blocks. Measured at ~47 GB/s on 16 MiB / 64 KiB
   target and ~19–21 GB/s on large buffers, versus the previous FastCDC's flat
   ~2 GB/s — chunking stopped being the pipeline bottleneck (disk I/O is now).
   Numbers: [`doc/benchmarks-2026-12-28-mothcdc.md`](doc/benchmarks-2026-12-28-mothcdc.md).
2. **SIMD hashing** — xxh128 via `std::simd` (portable_simd), throughput close
   to memory bandwidth on AVX2 hardware, versus rsync's MD5 (~0.6 GB/s). The
   exact figure is CPU-dependent and not measured here.
3. **Auto-negotiation** — peers agree on optimal parallelism, compression,
   hash, and chunk size based on CPU benchmarks and link speed.
4. **Parallel streams** — multiple concurrent TCP connections.
5. **Fast skip** — mtime + size check avoids chunking unchanged files.
   Explicit mtime preservation via `utimensat` ensures correctness even
   when `std::fs::copy` resets mtime to `now`.

---

## Project Status

What actually works today, verified on this tree (loopback: push, then a second
identical pass reports `0 chunks, 0 missing`, and the trees compare identical
including mtimes, modes, symlinks and hard links):

- **Local sync** `prsync -a SRC DST` — walker, chunker, mtime/permissions,
  symlinks, hard links, xattrs.
- **Push** `prsync -a SRC/ host:dst` — over TCP, TLS, QUIC, SSH tunnel, or via
  SSH orchestration that spawns `prsync --daemon` on the remote.
- **Special files (`-D`)** — char/block devices and FIFOs (`-a` implies
  `-D`): transferred as `SpecialFile` frames and recreated with
  `mknod`/`mkfifo` in local, push and pull paths; mode and mtime
  included, `--delete` prunes them like any file. Device nodes require
  `CAP_MKNOD` where they are created (FIFOs need no privilege).
- **`--delete`** — honoured in local, push and daemon-receive paths.
- **Resumability** — a real checkpoint file per transfer
  (`src/transfer/checkpoint.rs`), written by the receiver and consulted on
  restart.
- **Pull** `prsync host:/src ./dst` — the client connects and sends
  `Hello{capabilities:["native-v1","pull"]}`; the daemon serves its root through
  the same batched DirBatch/TinyBatch/BatchFileList protocol used by push, in
  reverse. The serve set is governed by the **daemon's** flags (`-l`, `-X`,
  `-H`, `-D`/`--specials`, `--exclude`, `--one-file-system`): a bare daemon
  serves plain files, dirs and empty dirs, no symlinks/hardlinks/xattrs/specials.
- **Auto-negotiation**, `--parallel` connections, batching, progress, dry-run,
  `--itemize-changes`, `--stats`, the bench harness.

Not usable / not wired, regardless of what `--help` implies:

- **`--rsync-compat`** — rsync *argument* parsing that re-dispatches to the
  native engine. No rsync wire protocol, so it cannot talk to a real `rsync`
  binary.
- **io_uring** — `src/io/uring.rs` implements `UringFile` and unit-tests it,
  but no transfer path uses it.
- **Persistent chunk index / warm start** — `src/scan/index.rs` is compiled and
  unit-tested; nothing in the scan or transfer path reads or writes it.

See [`doc/plan-implementation.md`](doc/plan-implementation.md) for the roadmap
and [`doc/AUDIT-2026-12-08.md`](doc/AUDIT-2026-12-08.md) for the audit this
status section was reconciled against.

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

If your home directory is mounted `noexec` (common on NixOS workstations), the
build scripts in `~/.cargo` cannot run there. Point the target directory at an
executable mount instead:

```shell
CARGO_TARGET_DIR=/tmp/prsync-target nix develop --command cargo build
CARGO_TARGET_DIR=/tmp/prsync-target nix develop --command cargo test
CARGO_TARGET_DIR=/tmp/prsync-target nix develop --command \
    cargo clippy --all-targets -- -D warnings
```

The lint set (`clippy::pedantic` + `nursery` + a few extras) lives in
`.cargo/config.toml`, so `cargo clippy` picks it up without extra flags.

---

## Acknowledgements

- **rsync** — the standard that has been moving files reliably for three decades
- **oc-rsync** — pure-Rust rsync reimplementation, reference for rsync protocol
- **ffsync** — the first Rust project to prove parallel FastCDC + zstd for fast sync

---

## License

**GNU General Public License v3.0** — see [LICENSE](LICENSE).
