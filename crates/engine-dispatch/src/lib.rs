//! Engine queue dispatch and the thread-to-async bridge.
//!
//! Moved down from the app shell services (#165): the shell constructs the one `EngineDispatch`
//! from the shell-owned `EngineHandle`; the project run entities submit jobs and poll their
//! outcome channels through this crate. No view or product screen lives here.

pub mod bridge;
pub mod dispatch;
pub mod handle;

pub use dispatch::{EngineDispatch, JobGuard, OwnerRegistration};
pub use handle::EngineHandle;
