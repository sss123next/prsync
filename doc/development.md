# Prsync — Development Conventions

**Date:** 2026-12-08
**Version:** 2.0 — reconciled against the working tree (`cargo test` = 256 unit
tests + 1 running doc-test, `cargo clippy --all-targets -- -D warnings` clean)
**Applies to:** all code in this repository

> **Reading rule for this file.** Sections marked **[current]** describe what
> the repository actually does today. Sections marked **[policy]** are
> conventions we hold; deviation is allowed but must be justified in the
> commit/PR message. Everything that is *not* current is called out explicitly,
> so nobody has to reverse-engineer the toolchain from prose.

---

## 1. Testing

### [current] What exists

- **256 unit tests**, all inside `#[cfg(test)] mod tests` in the module they
  test (43 such modules across `src/`).
- **6 doc-tests** (`cargo test --doc`): **1 runs** — the crate-level doc in
  `src/lib.rs` — and **5 are skipped**, fenced ```` ```ignore ```` in
  `net.rs:8`, `workpool.rs:11`, `progress.rs:15`, `progress.rs:63`,
  `metadata.rs:132` (audit finding L3, still open).
- Run them with plain `cargo test` (see [Quick reference](#8-quick-reference)
  for the exact `nix develop` invocation).
- **0 `#[ignore]` attributes** — the runnable suite is green, keep it that way.
- Benchmarks in `benches/` (Criterion, `harness = false`, all nine registered
  in `Cargo.toml`): `chunker_bench`, `hash_bench`, `transfer_bench`,
  `vs_rsync_bench`, `rolling_bench`, `matcher_bench`, `compress_bench`,
  `mothcdc_bench`, `transport_bench`.
- Two in-tree benchmark harnesses that are *not* Criterion and are not part of
  `cargo bench`: the `--bench-server` / `--bench-client` micro-benchmark
  (`src/bench.rs`), the matrix suite `--bench-suite` (`src/bench_suite/`,
  driven by `bench_release.sh`), plus a standalone `quic_bench` binary
  (`src/bin/quic_bench.rs`).

### [current] What does **not** exist

Do not write commands that assume these; they are not declared in
`[dev-dependencies]` (which contains only `criterion` and `rand`) and do not
appear in `Cargo.lock`:

| Thing | Status |
|-------|--------|
| `tests/` directory | does not exist — there are no integration tests |
| `cargo nextest` | not in the dev shell; use `cargo test` |
| `proptest`, `insta`, `loom`, `divan`, `dhat` | not dependencies |
| `src/test_helpers.rs` | does not exist |
| `tests/golden/`, `tests/fixtures/` | do not exist |
| GitHub Actions / CI | no `.github/` at all; see [CI pipeline](#ci-pipeline-current) |

### [policy] TDD workflow (Red–Green–Refactor)

| State | What |
|-------|------|
| **🔴 Red** | Write a failing test that expresses the desired behaviour |
| **🟢 Green** | Write the minimal code to pass the test |
| **🔵 Refactor** | Clean up both code and test under green |

Commit cadence: `test(scope): …` → `feat(scope): …` → `refactor(scope): …`.
Squash noisy history before merge, but keep the test and the implementation
separate in the review diff.

### [policy] Benchmark-driven development

| State | What |
|-------|------|
| **📊 Measure** | Capture current throughput/latency with a Criterion bench or `--bench-suite` |
| **⚡ Optimise** | Minimal change that improves the metric |
| **📐 Verify** | Bench improved **and** `cargo test` still green |

A performance commit should carry before/after numbers.

### [policy] Test targets by layer (tools that would be needed)

| Layer | Test type | Tool — availability |
|-------|-----------|---------------------|
| Pure functions (hash, chunk, codec) | unit + property | property testing needs `proptest` added first |
| Module logic (matcher, walker, codec) | unit + snapshot | snapshot needs `insta` added first |
| FFI / `unsafe` | Miri | see [Miri](#miri-current) — not set up |
| Concurrency (pipeline, sender, receiver) | loopback stress | two-pass loopback (see §8) is the current substitute |
| CLI args parsing | unit on `Args::parse_from` | exists in `src/cli/` |
| End-to-end send/receive | loopback | manual script only, not a `#[test]` — the biggest gap |

### Test organisation

```text
src/
├── scan/chunker.rs         # #[cfg(test)] mod tests lives next to the code
├── hash/xxhash.rs
└── lib.rs                  # the only doc-test that actually runs
benches/                    # Criterion benches (registered in Cargo.toml)
```

**Rules:**
- Unit tests live *inside* the module they test.
- Doc-tests only for `pub` API reachable from `src/lib.rs`.
- Fixtures for tests are generated with `tempfile` (already a dependency), not
  committed as files.
- **No `#[ignore]`** — fix it or defer the task explicitly.
- A test name states the behaviour (`pack_truncated_length_rejected`), not the
  implementation.

---

## 1.5. Code size limits

Во избежание антипаттерна Telegram Desktop (монолитная кодовая база):

| Метрика | Лимит | Проверка | Статус сейчас |
|---------|-------|----------|---------------|
| Строк в одном `.rs` | ≤1500 | `find src -name '*.rs' -exec wc -l {} +` | **нарушено**: `src/main.rs` = 2146 |
| Строк в модуле | ≤10 000 | `find src/<module> -name '*.rs' -exec wc -l {} +` | ok (макс. `transfer/` ≈ 3855) |
| Публичных типов в модуле | ≤30 | `cargo doc --document-private-items` review | ok |
| Глубина вложенности | ≤6 уровней | review + `clippy::too_many_arguments` | ok (3 fn несут `#[expect(clippy::too_many_arguments)]` с обоснованием) |

Превышение — сигнал к рефакторингу. `src/main.rs` — известный должок:
весь CLI-диспатч и локальный receive-путь живут в одном файле.

---

## 2. Code Style & Idioms

### Rust edition

**2021** (`Cargo.toml`). Not 2024 — `if let` chains in the original plan
require the 2024 prelude for edition-scoped semantics; the tree compiles fine
on 2021 with nightly, so no migration is scheduled.

### [current] Traits and dispatch

`Transport` is a **synchronous, object-safe** trait built on `std::io`:

```rust
pub trait Transport: Read + Write + Send {
    fn peer_ident(&self) -> &str;
    fn close(&mut self) -> Result<()>;
    fn close_write(&mut self) -> Result<()> { /* default */ }
}
```

Backends (`tcp`, `tls`, `ssh`, `stdio`, `quic`) are boxed (`Box<dyn Transport>`)
and chosen at **runtime** from CLI flags. `tokio` is pulled in only for
`s2n-quic`; the transfer path itself is blocking I/O on threads.

AFIT/TAIT examples that used to live in this document describe a design that
was never adopted — do not "modernise" `Transport` toward `async fn` in trait
without an explicit decision; the QUIC bridge already isolates the async world.

### Idioms — always

```rust
// — let-else for early return —
let Some(chunk) = iter.next() else { return Ok(()) };

// — match ergonomics —
let result = match (a, b) {
    (Some(x), Some(y)) if x == y => Ok(x),
    _ => Err(Error::Mismatch),
};
```

### Idioms — never

- `unwrap()` outside tests — `clippy::unwrap_used` is enabled and CI-equivalent
  runs use `-D warnings`, which currently holds.
- Silent `unsafe` — see [Safety guidelines](#6-safety-guidelines).
- Deeply nested closures — extract named functions.
- `Box<dyn Trait>` where `impl Trait` or enum dispatch suffices — with the
  deliberate exception of `Transport`, which must be object-safe.

### Naming

| Construct | Convention | Example |
|-----------|-----------|---------|
| Crates, types, traits | `UpperCamelCase` | `Chunker`, `MappedFile` |
| Functions, methods, locals | `snake_case` | `find_boundary()` |
| Constants, statics | `SCREAMING_CASE` | `MAX_FRAME_SIZE` |
| Acronyms | all-caps | `MmapFile`, `Blake3`, `AVX2` |
| Error handling | `anyhow::Result` + `.context()` at boundaries | — |

### Formatting

There is **no `rustfmt.toml`** — the tree is formatted with stock `rustfmt`
defaults (`max_width = 100`, 4 spaces, LF).

```bash
cargo fmt --all            # format
cargo fmt --all --check    # gate
```

### Clippy

The lint set is a cargo **config**, not a CLI flag — `.cargo/config.toml`:

```toml
[target.x86_64-unknown-linux-gnu]
rustflags = [
    "-C", "target-cpu=native",
    "-W", "clippy::pedantic",
    "-W", "clippy::nursery",
    "-W", "clippy::unwrap_used",
    "-W", "clippy::missing_errors_doc",
    "-A", "clippy::module_name_repetitions",   # allowed for prsync
    "-A", "clippy::similar_names",             # allowed for a/b sides
]
```

The tree is currently **clean** under:

```bash
cargo clippy --all-targets -- -D warnings
```

Keep it that way. Notes learned the hard way:

- `clippy::large_stack_frames` was renamed upstream to
  `clippy::large_unopt_stack_frames`, and it fires on the `Parser` derive in
  `src/cli/args.rs`; an item-level `#[allow]` does **not** cover a derive
  macro's token span — the file uses a module-level `#![allow(…)]` for that
  reason.
- Three transfer functions legitimately exceed the arity lint and carry
  `#[expect(clippy::too_many_arguments)]` with a one-line justification.
  Prefer `#[expect]` over `#[allow]` so suppression rot is itself a warning.
- Clippy caches results per file mtime. After editing config only, force a
  re-lint with `find src benches -name '*.rs' -exec touch {} +`.

---

## 3. Project Structure [current]

```text
prsync/
├── Cargo.toml              # single crate, edition 2021, license GPL-3.0-only
├── .cargo/config.toml      # rustflags: target-cpu=native + clippy lint set
├── rust-toolchain.toml     # nightly-2026-11-01, x86_64-unknown-linux-gnu
├── flake.nix / shell.nix   # nix dev shells + package
├── LICENSE                 # GPL-3.0 text
├── src/
│   ├── lib.rs              # module decls + crate docs (the library surface)
│   ├── main.rs             # CLI dispatch, local sync, push orchestration (2146 lines)
│   ├── daemon.rs           # --daemon receive loop (receiver only — see caveat)
│   ├── bench.rs            # --bench-server/--bench-client micro-benchmark
│   ├── net.rs              # socket helpers
│   ├── cli/                # args.rs (clap), compat.rs + rsync_args.rs (--rsync-compat), url.rs
│   ├── scan/               # walker.rs, chunker.rs (MothCDC), parallel_chunker.rs,
│   │                       # filter.rs, index.rs  ← index.rs is compiled but unwired
│   ├── hash/               # xxhash.rs, blake3_hash.rs, rolling.rs, simd_detect.rs
│   ├── compress/           # zstd_compress.rs, lz4_compress.rs
│   ├── io/                 # mmap_io.rs, positional.rs, prealloc.rs, profiler.rs,
│   │                       # uring.rs  ← uring.rs is compiled but unwired
│   ├── delta/              # matcher.rs, rsync_matcher.rs, patch.rs
│   ├── transfer/           # sender.rs, receiver.rs, pipeline.rs, workpool.rs,
│   │   │                   # negotiate.rs, checkpoint.rs, ssh_orchestrate.rs
│   │   ├── proto/          # frame.rs, codec.rs, manifest.rs, security.rs (path jail)
│   │   └── transport/      # mod.rs (trait), tcp.rs, tls.rs, ssh.rs, stdio.rs, quic.rs
│   ├── compat/             # negotiate.rs (transport detection/fallback),
│   │                       # metadata.rs (local metadata preservation), mod.rs
│   ├── tuner/              # calc.rs, link_speed.rs, probe.rs (auto-negotiation inputs)
│   ├── bench_suite/        # --bench-suite matrix + roundtrip validation
│   └── utils/              # progress.rs, stats.rs, signal.rs, exit_code.rs
├── src/bin/quic_bench.rs   # standalone QUIC throughput probe
├── benches/                # 9 Criterion benches
├── bench_release.sh        # drives --bench-suite over profiles
└── doc/                    # this file, plans, benchmarks, AUDIT
```

**Caveat worth repeating in every design doc:** pull mode works — the client
sends `Hello{capabilities:["native-v1","pull"]}` and `src/daemon.rs` serves
its root via `handle_prsync_pull`. `src/scan/index.rs` and `src/io/uring.rs`
are likewise dead weight until wired. See `doc/plan-implementation.md`.

### Module layout rules

- One concept → one file; modules are declared in `mod.rs` per directory.
- Public surface is re-exported from `src/lib.rs` so integrators `use
  prsync::scan::…` rather than reaching into files.
- Private helper modules prefixed with `_` (none today).

### Feature gates

**There are no cargo features.** `[features]` does not exist in `Cargo.toml`;
`rustls`, `s2n-quic` and the SSH transport are unconditional dependencies and
the transport is selected at runtime by flags (`--tls`, `--quic`, `--ssh`).
Consequences:

- `cargo build --features …` is not a thing here — any doc or CI snippet
  suggesting `--features loom` / `--features miri` is fiction.
- Trimming build size via features is future work.

---

## 4. Testing Process

### [current] Running tests

```bash
# Inside nix develop (see §8 for the CARGO_TARGET_DIR variant)
cargo test                        # 256 unit tests
cargo test --doc                  # 1 run, 5 ```ignore-skipped
cargo test chunker                # name filter
cargo test -- --nocapture         # see println! output
```

There is no nextest, no coverage gate, no snapshot review. The coverage table
below is a target, not a measurement — no coverage has ever been produced for
this tree without a config (`cargo llvm-cov` is available in the dev shell, but
nothing tracks a baseline).

### [policy] Coverage targets

| Area | Target |
|------|--------|
| Core (hash, chunker, codec) | ≥ 80% lines |
| Transfer (pipeline, sender, receiver) | ≥ 70% lines |
| CLI (args, compat parser) | ≥ 90% lines |
| Overall | ≥ 60% lines |

Measure with `cargo llvm-cov --html` once someone records a baseline.

### CI pipeline [current]

There is **no CI**: no `.github/`, no git hooks. The commands below are the
gate a human must run before pushing; they are exactly what the "Definition of
DONE" (§7.5) demands.

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo doc --no-deps          # rustdoc should stay warning-free
```

`cargo-audit` and `cargo-deny` are installed in the dev shell and can be run
ad hoc (`cargo audit`, `cargo deny check`); neither has a committed config and
neither is wired into any pipeline. Note that `cargo deny`'s default license
allow-list would need `GPL-3.0-only` added — the crate itself is GPL-3.0.

---

## 5. Performance Rules

### [current] Defaults

| Setting | Reality |
|---------|---------|
| Chunk algorithm | MothCDC (MinCDC + caterpillar coalescing), `src/scan/chunker.rs`; protocol v2 — v1/FastCDC peers are rejected by the daemon |
| Chunk size | negotiated between peers; `--block-size` only applies when no `chunk_target` was negotiated, and the sender echoes its `chunk_target` in every `FileManifest` |
| Hash | `xxh128` by default, `--checksum blake3` to switch |
| Compression | **off** for the `lan` profile, on for `internet`/`lossy`; `-z` forces it; `--compress-choice` default `lz4`, level `3` |
| Parallelism | multiple **TCP connections** (`--parallel N`, `0` = auto from link speed + cores). There is no hashing/scan thread pool sized by `--threads` — that flag is inert, as are `--par-streams` and `--batch-buf` |
| Change detection | mtime + size (never a checksum walk) |
| I/O | `read_at` (positional) on the chunking path, mmap on the fast-copy path, `fallocate` preallocation; io_uring module exists but is unused |
| SIMD | runtime CPU detection in `src/hash/simd_detect.rs`; the whole build additionally gets `-C target-cpu=native` from `.cargo/config.toml` |

### Benchmarking [current]

```bash
cargo bench --bench chunker_bench          # Criterion micro-benches
cargo bench --bench mothcdc_bench          # CDC throughput: MothCDC vs the old FastCDC baseline
cargo bench --bench vs_rsync_bench         # requires rsync in PATH

# End-to-end matrix (writes bench_report.md / bench_report.json)
./bench_release.sh
cargo run --release -- --bench-suite --bench-profile lan --bench-runs 3 --bench-validate

# Raw transport probe (two hosts, or two processes on one)
cargo run --release -- --bench-server
cargo run --release -- --bench-client 127.0.0.1:8731 --bench-size 1g

# Flamegraphs / profiling (tools present in the nix dev shell)
cargo flamegraph --bin prsync -- -a /src /dst
hyperfine 'rsync -a /src /a' 'target/release/prsync -a /src /b'
```

Beware: `bench_report.md` in the repo root is machine-generated output from a
previous run and contains rows that are not reproducible on this hardware. It
is data, not a specification.

### Allocation discipline [policy]

- Zero allocation in hot paths (chunking inner loop, hasher loop).
- Pre-allocate (`Vec::with_capacity`) and reuse frame buffers — the receiver
  keeps a pool of receive buffers and re-synthesises the 4-byte length prefix
  when decoding.
- Arena allocation (`bumpalo`) is *not* used — `bumpalo` appears in the lock
  only as someone else's transitive dependency. Don't claim it in docs.
- Profile before optimising; `heaptrack`/`perf` are in the dev shell.

---

## 6. Safety Guidelines

### Unsafe policy

**23 `unsafe` blocks across 14 files; 10 carry a `SAFETY:` comment.** The rule
below is the standard; the gap is known debt, listed at the end of this
section.

**Every `unsafe` block MUST have a `// SAFETY:` comment** stating which
preconditions are checked, why the call is sound here, and which invariants the
caller guarantees.

| Module | What for | Review |
|--------|----------|--------|
| `src/io/mmap_io.rs`, `src/io/positional.rs`, `src/io/prealloc.rs`, `src/io/mod.rs` | mmap lifetime, `pread`/`pwrite`, `posix_fallocate` | design + each new block |
| `src/hash/rolling.rs` | SIMD/intrinsic rolling window | design only |
| `src/transfer/transport/tcp.rs` | socket buffer `setsockopt` | design |
| `src/compat/metadata.rs` | `fchown`/`utimensat`/`mknod` syscalls, xattr buffers | design + each new block |

Debt: `unsafe` also appears in `src/transfer/pipeline.rs`, `sender.rs`,
`receiver.rs`, `src/transfer/proto/manifest.rs`, `src/utils/signal.rs`,
`src/daemon.rs`, `src/bench_suite/validation.rs`. The application-logic
locations contradict the "forbidden in application logic" rule and must either
gain a `SAFETY:` comment plus a justification for existing at all, or be
pushed down into `io`/`compat`.

### Forbidden patterns

- `#[repr(packed)]` without an alignment analysis
- transmute between unrelated types
- CVE-class patterns: symlink races (use `O_NOFOLLOW`), TOCTOU (stat+open →
  `openat`). Peer-supplied paths additionally pass `src/transfer/proto/security.rs`
  before any syscall.

### Miri [current]

Not set up. There is no `--features miri`; a whole-crate Miri run is impractical
while `s2n-quic`/`tokio` are unconditional dependencies. If Miri is introduced,
scope it to `hash`/`scan`/`transfer::proto` behind a dedicated dev profile.

### Supply chain

No `deny.toml`, no `cargo audit` gate, no `[features]`. Policy for a new
dependency: justify it in the commit message, prefer an existing dependency's
capability, and check whether it drags in `unsafe`. Remember the crate's own
license is **GPL-3.0-only**: any new dependency must be compatible with
distributing prsync under GPL-3.0.

---

## 7. Process

### Branching [current]

The working repository is a single `master` branch with direct commits; the
`feat/…` / `fix/…` + squash-merge flow below is the target for multi-person
work.

### Commit messages

Conventional Commits (matches the existing history):

```
type(scope): short summary (max 72 chars)
```

| Type | Usage |
|------|-------|
| `test` | tests only |
| `feat` | new behaviour |
| `fix` | bugfix |
| `perf` | performance |
| `refactor` | no behaviour change |
| `docs` | documentation |
| `chore` | build, tooling |

Example from the real history:

```
fix: batch handler now sets mtime for already-complete files
```

### Decision records

`doc/decisions/` does not exist. Decisions are recorded in the documents they
affect — `doc/plan-prsync-architecture.md`, `doc/plan-implementation.md`,
`doc/AUDIT-*.md`. If ADRs are ever introduced, migrate the decisions there
rather than duplicating them.

---

## 7.5. Definition of DONE

A task is done when ALL of these pass on the tree (inside `nix develop`, with
`CARGO_TARGET_DIR` if `/home` is `noexec`):

1. `cargo test` — all green (baseline: 256 unit + 1 doc-test)
2. `cargo clippy --all-targets -- -D warnings` — **zero** output
3. `cargo fmt --all --check` — no diff
4. Behaviour proof: two-pass loopback (see §8) — second pass must report
   `0 changed / 0 chunks`, and `diff -r --no-dereference` must be silent
5. Code committed with a Conventional Commit message
6. For performance work: before/after numbers in the commit message; a >5%
   regression needs written justification

---

## 8. Quick Reference

> **Окружение:** `/home` примонтирован `noexec` (NixOS). Скрипты сборки из
> `~/.cargo` там не исполняются, поэтому все cargo-команды запускаются либо
> внутри `nix develop`, либо через `nix develop --command`, а target лучше
> держать на исполняемом монтировании: `CARGO_TARGET_DIR=/tmp/prsync-target`.

```bash
# One-liners (no manual nix develop)
CARGO_TARGET_DIR=/tmp/prsync-target nix develop --command cargo build
CARGO_TARGET_DIR=/tmp/prsync-target nix develop --command cargo test
CARGO_TARGET_DIR=/tmp/prsync-target nix develop --command cargo clippy --all-targets -- -D warnings
CARGO_TARGET_DIR=/tmp/prsync-target nix develop --command cargo fmt --all --check
CARGO_TARGET_DIR=/tmp/prsync-target nix develop --command cargo bench --bench chunker_bench

# Release build + matrix benchmark
CARGO_TARGET_DIR=/tmp/prsync-target nix develop --command cargo build --release
./bench_release.sh

# Two-pass loopback proof (the closest thing this repo has to an e2e test)
mkdir -p /tmp/rt/src/nested
head -c 4194304 /dev/urandom > /tmp/rt/src/big.bin
echo hi > /tmp/rt/src/nested/small.txt
ln /tmp/rt/src/big.bin /tmp/rt/src/hard.txt
ln -s big.bin /tmp/rt/src/link.txt
setfattr -n user.comment -v hello /tmp/rt/src/nested/small.txt

target/debug/prsync --daemon --listen 127.0.0.1:8732 --dest /tmp/rt/dest -X &
target/debug/prsync -aH -X --stats -v /tmp/rt/src/ prsync://127.0.0.1:8732/dest
# repeat the client line: it must report 0 changed / 0 chunks
diff -r --no-dereference /tmp/rt/src /tmp/rt/dest && echo IDENTICAL
getfattr -d /tmp/rt/dest/nested/small.txt   # user.comment must be present

# Tools present in the nix dev shell
cargo llvm-cov · cargo deny · cargo audit · cargo flamegraph · hyperfine ·
heaptrack · valgrind · perf · iperf3 · cargo fuzz

# Tools NOT present (do not write docs/CI around them)
cargo nextest · cargo insta · proptest · loom · divan · cargo semver-checks · typos
```
