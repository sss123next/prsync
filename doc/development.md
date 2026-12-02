# Prsync — Development Conventions

**Date:** 2026-12-02
**Version:** 1.1
**Applies to:** all code in this repository

---

## 1. TDD Workflow (Red–Green–Refactor)

Every feature or bugfix follows three states:

| State | What | Who runs |
|-------|------|----------|
| **🔴 Red** | Write a failing test that expresses the desired behaviour | Developer |
| **🟢 Green** | Write the minimal code to pass the test — no more | Developer |
| **🔵 Refactor** | Clean up both code and test under green | Developer |

### Commit cadence

```
🔴 Add failing test for <feature>
🟢 Implement <feature> to pass test
🔵 Refactor <feature>
```

Each state may be its own commit. Squash before merging if the history would be noisy,
but keep the test introduction and implementation separate in the PR diff.

### Benchmark-Driven Development (for performance work)

Optimisations follow an analogous cycle:

| State | What |
|-------|------|
| **📊 Measure** | Write/run a benchmark capturing the current throughput or latency |
| **⚡ Optimise** | Apply the minimal change to improve the metric |
| **📐 Verify** | Confirm the benchmark improved and no functional tests regressed |

Benchmarks live in `benches/` and use Criterion. A performance PR must include
before/after numbers in the commit message.

### What to test

| Layer | Test type | Tool |
|-------|-----------|------|
| Pure functions (hash, chunk, checksum) | Unit + proptest | `cargo nextest` + `proptest` |
| Module logic (matcher, walker, codec) | Unit + snapshot | `insta` |
| FFI / unsafe blocks | Miri | `cargo +nightly miri test` |
| Concurrency (pipeline, sender, receiver) | Loom / stress | `loom` |
| CLI args parsing | Snapshot + golden files | `insta` + `tests/golden/` |
| Integration (send+receive loopback) | Integration in `tests/` | `cargo nextest` |
| Benchmarks vs rsync | Criterion + divan | `cargo bench` |
| Regression (bugs) | Unit test named `regr_<issue_id>` | `cargo nextest` |

### Test organisation

```text
src/
├── scan/
│   ├── chunker.rs
│   └── mod.rs              # #[cfg(test)] mod tests with unit tests
├── hash/
│   ├── xxhash.rs
│   └── mod.rs              # unit tests here
└── lib.rs                  # doc-tests for public API only

tests/
├── cli_tests.rs            # argument parsing + --help snapshot
├── integration.rs          # full pipeline loopback
├── compat_tests.rs         # rsync protocol compatibility
├── golden/                 # golden output files for CLI tests
└── fixtures/               # test data (small files, dir trees)
```

**Rules:**
- Unit tests live *inside* the module they test (`#[cfg(test)] mod tests { use super::*; }`).
- Integration tests live in `tests/` and import the crate as `extern crate prsync`.
- Doc-tests only for `pub` API in `src/lib.rs` — no doc-tests in internal modules.
- Test helper functions go in `src/test_helpers.rs` (gated by `#[cfg(test)]`).
- Fixtures are committed as literal files in `tests/fixtures/`, not generated.
- **No `#[ignore]`** — a failing test is fixed immediately, or the task is explicitly deferred.
  An ignored test that stays ignored loses its value as a safety net.
- **One assertion per test** — the test name describes what it checks
  (`hash_chain_broken_wrong_seq`, `pack_io_roundtrip`).

### Property-based testing (proptest)

Use `proptest` for:
- Chunking invariants: deterministic, size bounds, content-aligned boundaries
- Codec roundtrips: encode → decode → same frame
- Hash collisions: distinct inputs → distinct hashes (statistical)
- Delta engine: apply patch → same file

```rust
// Example: chunking invariant
#[proptest]
fn test_chunk_invariants(#[strategy(any::<Vec<u8>>().prop_filter("non-empty", |v| !v.is_empty()))] data: Vec<u8>) {
    let chunks = chunk_data(&data, 4096);
    for c in &chunks {
        prop_assert!(c.len >= 2048 && c.len <= 8192, "chunk out of bounds");
    }
    let reconstructed: Vec<u8> = chunks.iter().flat_map(|c| c.data.clone()).collect();
    prop_assert_eq!(data, reconstructed);
}
```

### Snapshot testing (insta)

Use `insta` for:
- CLI help output (`assert_display_snapshot!(help_string)`)
- Frame serialisation
- Manifest generation
- Error messages

Workflow: `cargo insta review` to accept/reject pending snapshots.

---

## 1.5. Code size limits

Во избежание антипаттерна Telegram Desktop (файлы >27 000 строк, монолитная кодовая база):

| Метрика | Лимит | Проверка |
|---------|-------|----------|
| **Максимум строк в одном файле `.rs`** | ≤1500 строк | `find src/ -name '*.rs' -exec wc -l {} +` |
| **Максимум строк в одном модуле** | ≤10 000 строк | `find src/<module>/ -name '*.rs' -exec wc -l {} +` |
| **Максимум публичных типов в одном модуле** | ≤30 | `cargo doc --document-private-items` review |
| **Глубина вложенности (max indent)** | ≤6 уровней | `clippy::too_many_arguments` + code review |

Превышение лимита — сигнал к рефакторингу: вынести модуль в отдельный файл или разбить
на несколько. Perf-критичные hot path'ы (хэширование, кодирование фреймов) могут нарушать
лимит строк с явным комментарием `// PERF: HOT PATH — размер оправдан`.

---

## 2. Code Style & Idioms

### Rust edition

**2021** until all target platforms ship a stable 2024-compatible rustc, then upgrade. No mixing per-crate.

### Idioms — always

```rust
// — let-else for early return —
let Some(chunk) = iter.next() else { return Ok(()) };

// — if-let chains —
if let Some(meta) = manifest.get(path)
    && meta.size >= MIN_SIZE
{
    process(meta);
}

// — match ergonomics —
let result = match (a, b) {
    (Some(x), Some(y)) if x == y => Ok(x),
    _ => Err(Error::Mismatch),
};

// — AFIT for async traits (nightly, tracked in rust-toolchain.toml) —
pub trait Transport {
    async fn send_frame(&mut self, frame: &Frame) -> Result<()>;
    async fn recv_frame(&mut self) -> Result<Frame>;
}

// — TAIT for opaque return types (nightly) —
pub type ChunkHasher = impl Hash;
pub fn make_hasher() -> ChunkHasher { xxhash_rust::xxh3::Xxh3::new() }
```

### Idioms — never

- `unwrap()` outside tests — use `?`, `.context()` (anyhow), or `.expect("reason")`
- `unsafe` outside `src/io/` and `src/hash/simd_detect.rs` without architecture review
- Deeply nested closures — extract named functions for readability
- `Box<dyn Trait>` where `impl Trait` or `enum dispatch` suffices

### Naming

| Construct | Convention | Example |
|-----------|-----------|---------|
| Crates, types, traits | `UpperCamelCase` | `Chunker`, `FastCdc` |
| Functions, methods, locals | `snake_case` | `find_boundary()` |
| Constants, statics | `SCREAMING_CASE` | `MIN_CHUNK_SIZE` |
| Type parameters | concise single letter | `T`, `H: Hash` |
| Acronyms | all-caps | `MmapFile`, `Blake3Hash`, `AVX2` |
| Error types | `XxxError` | `ChunkerError`, `CodecError` |
| Feature flags | `kebab-case` | `--rsync-compat`, `compress-choice` |

### Formatting

`rustfmt.toml` (checked in):

```toml
max_width = 100
hard_tabs = false
tab_spaces = 4
newline_style = "Unix"
use_small_heuristics = "Max"
```

**Always run `cargo +nightly fmt` before committing.** CI rejects if formatting diff.

### Clippy

`.cargo/config.toml`:

```toml
[target.x86_64-unknown-linux-gnu]
rustflags = [
    "-W", "clippy::pedantic",
    "-W", "clippy::nursery",
    "-W", "clippy::unwrap_used",
    "-W", "clippy::missing_errors_doc",
    "-A", "clippy::module_name_repetitions",   # allowed for prsync
    "-A", "clippy::similar_names",             # allowed for a/b sides
]
```

`cargo clippy --all-targets` must pass on CI.

---

## 3. Project Structure

```text
prsync/
├── Cargo.toml              # workspace root (or single crate)
├── src/
│   ├── lib.rs              # public API re-exports + crate docs
│   ├── main.rs             # thin binary dispatch
│   ├── cli/                # argument parsing
│   │   ├── args.rs         # clap-based parser (native mode)
│   │   ├── compat.rs       # --rsync-compat parser
│   │   └── rsync_args.rs   # rsync 3.5.2 option table
│   ├── scan/               # file tree walk + chunking
│   │   ├── chunker.rs      # FastCDC
│   │   ├── parallel_chunker.rs
│   │   ├── walker.rs       # tree walker
│   │   └── index.rs        # persistent chunk index (.prsync/)
│   ├── hash/               # hashing
│   │   ├── xxhash.rs
│   │   ├── blake3.rs
│   │   ├── rolling.rs      # rsync-compat rolling checksum
│   │   └── simd_detect.rs  # CPU feature detection
│   ├── compress/           # compression
│   │   ├── zstd.rs
│   │   ├── lz4.rs
│   │   └── zlib.rs         # rsync-compat DEFLATE
│   ├── transfer/           # network transfer
│   │   ├── proto/          # wire protocol (frame, codec, manifest)
│   │   ├── transport/      # TLS, TCP, SSH, QUIC backends
│   │   ├── pipeline.rs     # threaded pipeline orchestration
│   │   ├── sender.rs       # sending engine
│   │   └── receiver.rs     # receiving engine
│   ├── io/                 # filesystem I/O
│   │   ├── mmap.rs
│   │   ├── positional.rs
│   │   ├── prealloc.rs
│   │   └── uring.rs        # io_uring (optional, Linux)
│   ├── delta/              # delta matching + patching
│   │   ├── matcher.rs
│   │   ├── diff.rs
│   │   └── patch.rs
│   ├── compat/             # rsync protocol compatibility
│   │   ├── protocol.rs     # rsync protocol 30-33
│   │   ├── checksum_neg.rs
│   │   └── compress_neg.rs
│   └── utils/              # logging, progress, signal, stats
├── benches/                # criterion + divan benchmarks
├── tests/                  # integration tests
├── doc/                    # documentation
├── deny.toml               # cargo-deny configuration
├── rustfmt.toml            # formatting rules
└── rust-toolchain.toml     # pinned nightly
```

### Module layout rules

- One concept → one file. No `mod.rs` except for directory roots (edition 2024 prefers `directory/mod.rs` only at top level; inner modules are `chunker.rs`).
- Re-export public API in `src/lib.rs` so integrators `use prsync::Chunker`, not `use prsync::scan::chunker::Chunker`.
- Private helper modules prefixed with `_` (e.g. `_ffi.rs`).

### Feature gates

```toml
[features]
default = ["native", "tcp"]
native  = []                  # prsync native wire protocol
tcp     = []                  # plain TCP transport
tls     = ["dep:rustls"]     # TLS 1.3 transport
ssh     = ["dep:ssh2"]       # SSH transport (rsync-compat)
quic    = ["dep:quinn"]      # QUIC transport (optional)
compat  = ["ssh"]             # full --rsync-compat mode
```

---

## 4. Testing Process

### Running tests

```bash
# Always use nextest for speed
cargo nextest run                    # all tests
cargo nextest run -p prsync         # single crate
cargo test --doc                     # doc-tests (nextest doesn't support them yet)

# With coverage
cargo llvm-cov nextest --lcov --output-path lcov.info

# Property tests (more iterations = more confidence)
PROPTEST_CASES=10000 cargo nextest run proptest_

# Snapshot review
cargo insta review

# Concurrency stress (if loom feature enabled)
LOOM_MAX_THREADS=8 LOOM_MAX_BRANCHES=10000 cargo nextest run --features loom
```

### Coverage targets

- **Каждый `pub fn` должен быть покрыт тестом** (исключение: тривиальные делегирующие методы).
- **Каждый `pub enum`** — тест на каждое значимое состояние (Ack/Ping/Pong для FramePayload).
- **Ошибки и граничные условия** — отдельные тесты (`overflow`, `wrong_seq`).

| Area | Target |
|------|--------|
| Core (hash, chunk, codec, matcher) | ≥ 80% lines |
| Transfer (pipeline, sender, receiver) | ≥ 70% lines |
| CLI (args, compat parser) | ≥ 90% lines |
| Overall | ≥ 60% lines |

### CI pipeline (GitHub Actions)

```yaml
steps:
  - uses: actions/checkout@v4
  - uses: taiki-e/install-action@v2
    with:
      tool: cargo-nextest,cargo-deny,cargo-llvm-cov,cargo-semver-checks,typos
  - run: cargo fmt --check
  - run: cargo clippy --all-targets
  - run: cargo deny check advisories licenses bans
  - run: cargo audit
  - run: typos .
  - run: cargo nextest run --profile ci
  - run: cargo llvm-cov nextest --lcov --output-path lcov.info
  - run: cargo doc --no-deps
```

---

## 5. Performance Rules

### Default configuration

| Setting | Value |
|---------|-------|
| Chunk algorithm | FastCDC, gear-hash rolling |
| Target chunk size | 256 KiB (≤1 GiB file), 1 MiB (>1 GiB) |
| Hash | xxh128 (AVX2 if available, else SSE4.2) |
| Compression | zstd -1 (fastest level) |
| Threads | `available_cores` (scanner + hasher pools), 4× transfer streams |
| I/O | mmap for reads, `fallocate` + positional writes |
| SIMD | Runtime-detected via `raw_cpuid` → dispatch |

### Benchmarking

```bash
# Micro benchmarks
cargo bench --bench chunker_bench
cargo bench --bench hash_bench

# Full comparison vs rsync (requires rsync installed)
cargo bench --bench vs_rsync_bench

# Flamegraph profiling
cargo flamegraph --bin prsync -- --source /big/file --dest /tmp/copy

# Heap profiling with heaptrack (from nix shell)
heaptrack cargo run --release -- --source /big/file --dest /tmp/copy

# Custom runtime benchmarks
hyperfine --warmup 3 \
  'rsync --whole-file /big/file /tmp/cp' \
  'target/release/prsync /big/file /tmp/cp'
```

### Allocation discipline

- Zero allocation in hot paths (chunking inner loop, hasher inner loop).
- Pre-allocate buffers: `Vec::with_capacity`, `SmallVec<[T; K]>` for small collections.
- Use `bumpalo` arena for temporary chunk metadata during pipeline processing.
- Profile with `dhat` (`--cfg dhat`) before optimising — never guess.
- `#[inline]` on small, frequently-called functions only (trivial getters, SIMD dispatch).

### SIMD dispatch pattern

```rust
// src/hash/simd_detect.rs
#[inline(always)]
pub fn hash_xxh128(data: &[u8]) -> [u8; 16] {
    match CpuFeatures::detect() {
        Avx2 => xxhash_rust::xxh3::xxh128_avx2(data),
        Sse4 => xxhash_rust::xxh3::xxh128_sse2(data),  // SSE2 matches SSE4.2 perf here
        _    => xxhash_rust::xxh3::xxh128(data),         // portable fallback
    }
}
```

---

## 6. Safety Guidelines

### Unsafe policy

`unsafe` is permitted only in these modules without special review:

| Module | What for | Review required? |
|--------|----------|------------------|
| `src/io/mmap.rs` | `Mmap::as_slice()` raw pointer | Yes — design + each new block |
| `src/hash/simd_detect.rs` | CPUID, SIMD intrinsic dispatch | Yes — design only |
| `src/io/uring.rs` | io_uring SQEs, kernel ABI | Yes — design + each new op |
| `src/transfer/proto/codec.rs` | Zero-copy `&[u8]` → struct casts | Yes — design |

**Every `unsafe` block MUST have a `// SAFETY:` comment** stating:
1. Which preconditions are checked (and where)
2. Why the call is safe at this point
3. Which invariants the caller guarantees

```rust
// SAFETY:
// - `ptr` is non-null (checked above: `if ptr.is_null() { return Err(...) }`)
// - `ptr` points to at least 16 bytes of valid, aligned memory
//   (guaranteed by the mmap len check at line 42)
// - No other thread writes to this region during the call
//   (exclusive access held via `self.mutex`)
let chunk_ref = unsafe { &*(ptr as *const ChunkMeta) };
```

### Forbidden patterns

- `unsafe` in application logic (CLI, scanner, walker, matcher, diff, stats)
- `#[repr(packed)]` without alignment padding analysis
- Transmute between unrelated types
- CVE-class patterns: symlink races (use `O_NOFOLLOW`), TOCTOU (stat+open → `openat`)

### Miri

```bash
# Run Miri on CI for all unsafe-carrying modules
cargo +nightly miri test --features miri 2>&1 | tail -5
```

A Miri failure = immediate block on the PR.

### Supply chain

```toml
# deny.toml (checked in)
[advisories]
severity-threshold = "high"

[bans]
deny = ["duplicate"]   # no two versions of the same crate

[licenses]
allow = ["MIT", "Apache-2.0", "ISC", "BSD-3-Clause"]
```

All new dependencies require PR review justification:
- Why is this crate needed?
- Is there a lighter alternative? (Avoid pulling in `tokio` just for a timeout)
- Audit: does the crate contain `unsafe` we can avoid?

---

## 7. Process

### Branching

```text
main       — production-ready, CI-green, reviewed
feat/xxx   — feature branches, merged via squash merge
fix/xxx    — bugfix branches
```

### Commit messages

Follow [Conventional Commits](https://www.conventionalcommits.org/):

```
type(scope): short summary (max 72 chars)

Longer explanation wrapping at 72 chars, if needed.
Refers to #issue, references decision log, etc.
```

| Type | Usage |
|------|-------|
| `test` | Adding/rewriting tests (🔴) |
| `feat` | New feature or passing implementation (🟢) |
| `refactor` | Code change under green (🔵) |
| `fix` | Bugfix |
| `perf` | Performance optimisation |
| `docs` | Documentation only |
| `chore` | Build, CI, tooling |

Examples:
```
test(scan): add proptest for chunker invariants

feat(scan): implement FastCDC content-defined chunking

refactor(hash): extract SIMD dispatch into simd_detect.rs

fix(transfer): handle partial TLS frame correctly

perf(io): use fallocate for preallocation, reducing fragmentation

docs: add development.md with process conventions
```

### PR checklist

Before merging, every PR must:
- [ ] All CI checks pass (fmt, clippy, nextest, deny, audit, typos)
- [ ] New code has tests (unit + proptest where appropriate)
- [ ] Snapshot tests reviewed (`cargo insta review`)
- [ ] No `unwrap()` in non-test code (use `?` or `.expect("reason")`)
- [ ] `unsafe` blocks have `// SAFETY:` comments
- [ ] Coverage did not regress (`cargo llvm-cov`)
- [ ] Benchmarks did not regress (compare to `main`)
- [ ] `cargo doc --no-deps` builds without warnings

### Decision log

Significant architectural decisions are recorded in `doc/decisions/` as ADRs (Architecture Decision Records):

```markdown
# ADR-001: FastCDC over fixed-size blocks

**Date:** 2026-11-23

**Context:** Need content-defined chunking for efficient delta transfer.
Fixed-size blocks shift on insertion/deletion, invalidating all hashes.

**Decision:** Use FastCDC with gear-hash rolling window.

**Consequences:**
+ Content-aligned boundaries → efficient deltas
+ ±50% chunk size variation minimises metadata overhead
+ SIMD-accelerable gear table (lookup, no branching)
- Non-uniform chunk sizes complicate parallelism slightly
```

---

## 7.5. Definition of DONE

Задача считается выполненной, если выполнены ВСЕ пункты:

1. **Все тесты проходят**: `cargo nextest run` (или `cargo test`)
2. **Нет предупреждений компилятора**: `cargo check --all-targets`
3. **Нет предупреждений clippy**: `cargo clippy --all-targets -- -D warnings`
4. **Бенчмарки не регрессировали**: `cargo bench` — сравнение с `main` (любая регрессия >5% требует
   обоснования в commit message)
5. **Код закоммичен с осмысленным сообщением** (Conventional Commits)
6. **Тесты новой функциональности написаны до или вместе с кодом** (TDD)

Для performance-задач дополнительно:
7. **До/после цифры в commit message** (старое значение → новое, единицы измерения)
8. **Если регрессия неизбежна** — задокументирована в commit message с объяснением почему

---

## 8. Quick Reference

> **Окружение:** `/home` примонтирован `noexec` (NixOS). Все команды сборки и тестирования
> выполняются внутри `nix develop`. Если `target/` на noexec-файловой системе, используйте
> `CARGO_TARGET_DIR=/tmp/prsync-target`.

```bash
# Enter dev shell
nix develop

# Everyday commands (inside nix develop)
cargo nextest run                                    # run all tests
cargo nextest run -p prsync -- test_name            # run specific test
PROPTEST_CASES=10000 cargo nextest run proptest_    # extensive property tests
cargo insta review                                   # accept/reject snapshots
cargo clippy --all-targets                           # lint
cargo +nightly fmt                                   # format
cargo bench                                          # benchmarks
cargo llvm-cov nextest --lcov --output-path lcov.info  # coverage
cargo deny check                                     # licenses + advisories
cargo audit                                          # security audit
cargo doc --no-deps --open                           # documentation

# With custom target dir (if /home is noexec)
CARGO_TARGET_DIR=/tmp/prsync-target cargo build --release

# Running the binary
cargo run -- --source /path --dest /path
cargo run --release -- --source /path --dest /path

# One-liner without entering nix develop
nix develop --command cargo nextest run
```
