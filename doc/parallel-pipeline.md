# Parallel Pipeline Architecture

## Problem

Currently `send_file` / `send_file_parallel` and `receive_file` / `receive_file_parallel`
perform compression and decompression **sequentially within each connection thread**.
This underutilises multi-core CPUs when compression is enabled (lz4, zstd), limiting
throughput to ~400–480 MB/s regardless of transport speed.

## Measured bottleneck (TCP + zstd/3, 64 MiB loopback)

| Phase | Time | % |
|-------|------|---|
| read (TCP) | ~10–18 ms | ~8 % |
| **decompress (zstd/3)** | **~110–150 ms** | **~80 %** |
| write (pwrite64) | ~10–20 ms | ~12 % |
| **total** | **133–173 ms** | 100 % |

Decompression is 80 % of wall-clock time. Compression in sender is analogous.

## Solution: Shared Work Pool

A **thread pool** (`num_cpus` workers) that accepts CPU-bound tasks via a
`crossbeam::channel` and returns results.  The pool is **shared across all
connections** in `send_file_parallel` / `receive_file_parallel`, so that:

- 8 connections with 4 workers → workers are evenly loaded
- 2 connections with 8 workers → all cores utilised
- Burst of chunks from one connection → spread across all workers

### Architecture

```
       ┌──────────────────┐
       │  Shared WorkPool │  (M = num_cpus workers, bounded channel)
       │  ┌────┬────┬────┐│
       │  │ W1 │ W2 │ W3 ││  ← crossbeam-channel receive loop
       │  └─┬──┴──┬──┴──┬┘│
       │    │     │     │  │
       └────┼─────┼─────┼──┘
            │     │     │
      ┌─────┘  ┌──┘     └──────┐
      │       │                │
  conn 1   conn 2 ...      conn N
  (thread) (thread)        (thread)
```

### Sender Flow (`send_file_parallel`)

```
For each connection thread:
  for each chunk hash:
    data = src_data[offset..]
    ──► WorkPool::execute(|| compressor.compress(data))
        (blocking recv on oneshot)
    ◄── compressed
    write_all(header + compressed) to transport
```

The pool **progresses compression on a different core** while the connection
thread is blocked on the transport write of the *previous* chunk (pipelining).

Because `compress()` takes `&self` and `Compressor: Sync`, a single compressor
instance is shared safely via `Arc`.

### Receiver Flow (`receive_file_parallel`)

```
For each connection thread:
  read header + compressed data from transport
  ──► WorkPool::execute(move || {
          let decompressed = compressor.decompress(compressed);
          writer.write_at_pwrite(offset, &decompressed)
      })
      (fire-and-forget, no blocking)
  continue to next chunk
```

`pwrite64` is thread-safe, so decompression + write happen atomically in the
worker without contention.  No lock needed.

After all chunks are dispatched, the connection thread awaits completion via
a barrier / count-down latch before sending `Complete`.

### Build manifest (`build_file_manifest`)

Already has `hash::hash_chunks_parallel()` — just needs to be wired in
instead of the sequential `hash_default()` call.

## Expected improvement (Amdahl)

| Scenario | Now | 4 workers | Speedup |
|----------|-----|-----------|---------|
| TCP + none  | 3600 MB/s | 3600 MB/s (I/O bound) | 1.0× |
| TCP + lz4   | 400 MB/s  | ~1100 MB/s            | 2.7× |
| TCP + zstd  | 480 MB/s  | ~1300 MB/s            | 2.7× |
| TLS + none  | 1400 MB/s | 1400 MB/s (TLS in lib) | 1.0× |
| TLS + zstd  | 370 MB/s  | ~1000 MB/s            | 2.7× |

Amdahl: 80 % parallel, 20 % serial → 1 / (0.20 + 0.80/4) = 2.7×

## Implementation steps

1. **`src/transfer/workpool.rs`** — `WorkPool<T>` struct
   - `new(num_workers)` — spawns M threads, each looping on a rx channel
   - `execute<F, R>(f)` — sends closure to pool, returns `oneshot::Receiver<R>`
   - `execute_async<F>(f)` — fire-and-forget for receiver path
   - Uses `crossbeam::bounded_channel` + `std::sync::mpsc::oneshot` (or manual)
   
2. **`build_file_manifest`** — replace sequential hash with `hash_chunks_parallel`

3. **`send_file_parallel`** — pass `WorkPool` ref to each connection thread,
   wrap `compressor.compress()` in `pool.execute()`

4. **`receive_file_parallel`** — pass `WorkPool` ref, wrap decompress+write
   in `pool.execute_async()`, add `Arc<AtomicUsize>` chunk counter + barrier

5. **Smoke test** — quick integration test with TCP+zstd, verify no regressions

6. **Full benchmark** — run comprehensive matrix, compare with previous report

## Thread-safety notes

- `Compressor: Sync` — `compress(&self)` and `decompress(&self)` OK from any thread
- `MappedFile.as_slice()` returns `&[u8]` — shared read-only, `Send + Sync`
- `PositionalWriter.write_at_pwrite()` uses `pwrite64` — thread-safe per fd
- `Transport::write_all()` — NOT thread-safe; each connection owns its transport
