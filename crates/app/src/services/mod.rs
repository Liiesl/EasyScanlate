//! Shell-owned async services (issue #148, plan section 6.1), now in the engine-dispatch crate
//! (#165). The aliases keep the shell's existing `crate::services::engine_dispatch` and
//! `crate::services::bridge` paths stable.

pub(crate) use easyscanlate_engine_dispatch::{bridge, dispatch as engine_dispatch};
