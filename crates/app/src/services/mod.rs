//! Shell-owned async services (issue #148, plan section 6.1):
//! the thread-to-async bridge and the EngineQueue dispatch
//! service consumed by the Phase 6 run entities (#149-#153).
//! The dispatch service is constructed once inside
//! ShellServices (shell/services.rs); run entities receive it
//! through the shell bundle like every other service handle.

pub(crate) mod bridge;
pub(crate) mod engine_dispatch;
