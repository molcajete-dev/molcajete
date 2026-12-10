//! Threads that encode the images of a frame, shared by every session.
//!
//! The pixel phase of a flush cuts what changed into rectangles and encodes
//! each of them (PNG, zstd image or JPEG). Those encodings are independent of
//! each other and take most of a large frame's time, so they run side by
//! side here; the instructions are still written in the original order
//! afterwards (see `Display::emit_rects`).
//!
//! The pool is bounded and shared rather than per session, so that a busy
//! session cannot take every core: by default it has half the cores the
//! process may use, at most 8 (`--encode-threads`).

use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};

use rayon::{ThreadPool, ThreadPoolBuilder};
use tracing::{info, warn};

use super::encode::{EncodeScratch, ZstdEncoder, shrink_if_oversized};

struct CachedPool {
    threads: usize,
    pool: Option<Arc<ThreadPool>>,
}

/// Threads of the pool as configured (0: the default).
static THREADS: AtomicUsize = AtomicUsize::new(0);
/// The pool, built on first use (or rebuilt when `set_threads` changes the
/// effective thread count), or `None` when frames encode on the session's
/// own thread.
static POOL: RwLock<Option<CachedPool>> = RwLock::new(None);

/// Upper bound of the default number of threads.
const MAX_DEFAULT_THREADS: usize = 8;

fn effective_threads(configured: usize) -> usize {
    match configured {
        0 => default_threads(),
        n => n,
    }
}

/// Sets the number of encoding threads; 1 encodes on the session's own
/// thread, 0 chooses. Existing displays keep their pool; new displays pick
/// up the updated pool.
pub fn set_threads(threads: usize) {
    THREADS.store(threads, Ordering::Relaxed);
    let target = effective_threads(threads);
    let mut guard = POOL.write().unwrap_or_else(|e| e.into_inner());
    if guard
        .as_ref()
        .is_some_and(|cached| cached.threads != target)
    {
        *guard = None;
    }
}

fn default_threads() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get() / 2)
        .clamp(1, MAX_DEFAULT_THREADS)
}

/// The shared pool, if images or RemoteFX Progressive tiles are processed on one.
pub(crate) fn shared() -> Option<Arc<ThreadPool>> {
    let target = effective_threads(THREADS.load(Ordering::Relaxed));
    {
        let guard = POOL.read().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = guard.as_ref()
            && cached.threads == target
        {
            return cached.pool.clone();
        }
    }
    let mut guard = POOL.write().unwrap_or_else(|e| e.into_inner());
    let target = effective_threads(THREADS.load(Ordering::Relaxed));
    if let Some(cached) = guard.as_ref()
        && cached.threads == target
    {
        return cached.pool.clone();
    }
    let pool = if target <= 1 {
        info!("encoding images on the session threads");
        None
    } else {
        match ThreadPoolBuilder::new()
            .num_threads(target)
            .thread_name(|i| format!("encode-{i}"))
            .build()
        {
            Ok(pool) => {
                info!(threads = target, "encoding images on a shared pool");
                Some(Arc::new(pool))
            }
            Err(err) => {
                warn!(error = %err, "no encoding pool, encoding images on the session threads");
                None
            }
        }
    };
    *guard = Some(CachedPool {
        threads: target,
        pool: pool.clone(),
    });
    pool
}

#[derive(Default)]
struct ThreadEncoder {
    rgba: Vec<u8>,
    scratch: EncodeScratch,
    zstd: Option<ZstdEncoder>,
}

thread_local! {
    /// Per-thread encoding buffers and zstd encoder, created on first use and
    /// reused across rectangles (`EncodeScratch` and the zstd context can be
    /// several megabytes).
    static ENCODER: RefCell<ThreadEncoder> = RefCell::new(ThreadEncoder::default());
}

/// Runs `f` with this thread's reusable RGBA extraction buffer, image encoding
/// scratch buffers, and lazily initialized zstd encoder.
pub(super) fn with_encoder<T>(
    f: impl FnOnce(&mut Vec<u8>, &mut EncodeScratch, &mut Option<ZstdEncoder>) -> T,
) -> T {
    ENCODER.with_borrow_mut(|state| {
        let out = f(&mut state.rgba, &mut state.scratch, &mut state.zstd);
        shrink_if_oversized(&mut state.rgba);
        state.scratch.shrink_if_oversized();
        out
    })
}

/// Returns this thread's zstd encoder, initializing it on first use.
pub(super) fn zstd_mut(slot: &mut Option<ZstdEncoder>) -> Option<&mut ZstdEncoder> {
    if slot.is_none() {
        *slot = ZstdEncoder::new().ok();
    }
    slot.as_mut()
}
