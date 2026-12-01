//! Work pool for CPU-bound tasks (compression, decompression, hashing).
//!
//! A `WorkPool` manages a fixed set of worker threads that process tasks
//! submitted via `execute()` (returns a result) or `execute_async()`
//! (fire-and-forget).  It is designed for the prsync pipeline where
//! compression and decompression are CPU-bound and should be offloaded
//! from connection I/O threads.
//!
//! # Example
//!
//! ```ignore
//! use crate::transfer::workpool::WorkPool;
//!
//! let pool = WorkPool::new(4);
//! let rx = pool.execute(|| 2 + 2);
//! assert_eq!(rx.recv().unwrap(), 4);
//! ```

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

use anyhow::Result;
use crossbeam::channel::{bounded, Receiver, Sender};

/// A task wrapper — a boxed closure that can be sent across threads.
type Task = Box<dyn FnOnce() + Send>;

/// A shared work-pool handle.  Cloning creates a new reference to the
/// same underlying pool; the pool shuts down when all handles are dropped.
#[derive(Clone)]
pub struct WorkPool {
    tx: Sender<Task>,
    /// Shared flag: when set, workers stop accepting new tasks.
    shutdown: Arc<AtomicBool>,
}

impl WorkPool {
    /// Create a new work pool with `num_workers` threads.
    ///
    /// Each worker runs a loop pulling tasks from a bounded channel
    /// and executing them.  The channel capacity is `num_workers * 4`
    /// to allow burst submission without unbounded growth.
    ///
    /// # Panics
    ///
    /// Panics if `num_workers == 0` (use `std::thread::spawn` directly
    /// for single-task offload).
    pub fn new(num_workers: usize) -> Self {
        assert!(num_workers > 0, "WorkPool requires at least 1 worker");

        let (tx, rx) = bounded::<Task>(num_workers * 4);
        let shutdown = Arc::new(AtomicBool::new(false));

        for _ in 0..num_workers {
            let rx: Receiver<Task> = rx.clone();
            let flag = Arc::clone(&shutdown);
            std::thread::spawn(move || loop {
                // Check shutdown flag first (lock-free)
                if flag.load(Ordering::Acquire) {
                    break;
                }
                // Try to receive; exit on disconnection (all senders dropped)
                match rx.recv() {
                    Ok(task) => task(),
                    Err(_) => break, // channel disconnected
                }
            });
        }

        Self { tx, shutdown }
    }

    /// Submit a task and return a `Receiver` that delivers the result.
    ///
    /// The closure `f` is executed on a worker thread.  The returned
    /// `Receiver` yields exactly one value (or an error if the pool
    /// has shut down).
    ///
    /// This is **blocking from the worker's perspective** — the worker
    /// calls `f()` before processing the next task.  Use
    /// [`execute_async`] when no result is needed.
    pub fn execute<F, R>(&self, f: F) -> Result<Receiver<R>>
    where
        F: FnOnce() -> R + Send + 'static,
        R: Send + 'static,
    {
        let (tx, rx) = bounded(1);
        self.tx
            .send(Box::new(move || {
                let result = f();
                let _ = tx.send(result);
            }))
            .map_err(|_| anyhow::anyhow!("work pool shut down"))?;
        Ok(rx)
    }

    /// Submit a fire-and-forget task (no result returned).
    ///
    /// Useful for the receiver path where decompression + pwrite can
    /// happen entirely in the worker.
    pub fn execute_async<F>(&self, f: F) -> Result<()>
    where
        F: FnOnce() + Send + 'static,
    {
        self.tx
            .send(Box::new(f))
            .map_err(|_| anyhow::anyhow!("work pool shut down"))
    }

    /// The number of pending tasks in the channel (approximate).
    pub fn pending(&self) -> usize {
        self.tx.len()
    }

    /// The total capacity of the channel.
    pub fn capacity(&self) -> usize {
        self.tx.capacity().unwrap_or(0)
    }
}

impl Drop for WorkPool {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        // The channel is dropped when all `WorkPool` clones are dropped.
        // Workers see `recv() == Err(Disconnected)` and exit.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn test_execute_with_result() {
        let pool = WorkPool::new(2);
        let rx = pool.execute(|| 42).unwrap();
        assert_eq!(rx.recv().unwrap(), 42);
    }

    #[test]
    fn test_execute_async() {
        let counter = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&counter);
        let pool = WorkPool::new(2);

        pool.execute_async(move || {
            c.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();

        // Give the worker time to execute
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(counter.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn test_multiple_tasks() {
        let pool = WorkPool::new(4);
        let mut receivers = Vec::new();
        for i in 0..10 {
            let rx = pool.execute(move || i * i).unwrap();
            receivers.push(rx);
        }
        for (i, rx) in receivers.into_iter().enumerate() {
            assert_eq!(rx.recv().unwrap(), i * i);
        }
    }

    #[test]
    fn test_pool_shutdown() {
        let pool = WorkPool::new(2);
        // Drop triggers shutdown
        drop(pool);
        // A new pool should still work
        let pool2 = WorkPool::new(2);
        let rx = pool2.execute(|| true).unwrap();
        assert!(rx.recv().unwrap());
    }
}
