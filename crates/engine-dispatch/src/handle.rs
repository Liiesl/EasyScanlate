//! Cloneable handle to the one engine pool.
//!
//! Moved down from the shell services bundle (#165): the shell constructs it, the engine
//! dispatch service and project runs consume it.

use std::sync::{Arc, Mutex, MutexGuard};

use easyscanlate_engine_pool::EnginePool;

/// Cloneable handle to the one engine pool.
///
/// The pool itself is a plain service struct (cached engines plus the dispatch queue), not view
/// state. The Arc<Mutex<..>> wrapper is the sharing seam: clones of this handle - and background
/// jobs carrying one - lock the same pool instance. Locking is for short cache/queue bookkeeping
/// only; engine execution itself runs unlocked on background executors in the later dispatch
/// issues, never under this mutex.
#[derive(Clone)]
pub struct EngineHandle {
    pool: Arc<Mutex<EnginePool>>,
}

impl EngineHandle {
    pub fn new() -> Self {
        Self {
            pool: Arc::new(Mutex::new(EnginePool::new())),
        }
    }

    /// The shared pool behind this handle. Clones share the Arc.
    #[cfg(any(test, feature = "test-support"))]
    pub fn pool(&self) -> &Arc<Mutex<EnginePool>> {
        &self.pool
    }

    /// Lock the shared pool for a short bookkeeping operation.
    ///
    /// # Panics
    ///
    /// Panics if the mutex is poisoned (a previous holder panicked while holding it), matching the
    /// settings store's lock rule.
    pub fn lock(&self) -> MutexGuard<'_, EnginePool> {
        self.pool
            .lock()
            .expect("engine pool mutex must not be poisoned")
    }
}

