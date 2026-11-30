//! Force-time guards shared with static effect evidence. This catalogue
//! describes requirements; it cannot produce a grant.

use super::CoreOp;
use crate::HostCapability;

pub(crate) struct NativeHostEffect {
    pub(crate) guard: HostCapability,
    /// True if forcing this primitive needs no additional, opaque evidence.
    pub(crate) complete: bool,
}

impl CoreOp {
    pub(crate) const fn native_host_effect(self) -> Option<NativeHostEffect> {
        use CoreOp::*;
        use HostCapability::*;
        let (guard, complete) = match self {
            IoRead | IoExists | CsvRead | ArrowRead | ParquetRead | FsList => (FileRead, true),
            IoWrite | CsvWrite | ArrowWrite | ParquetWrite | FsMkdir => (FileWrite, true),
            // Admitting a file does not supply evidence for its callback.
            ArrowFold | ArrowFoldUntil => (FileRead, false),
            IoPrint => (ConsoleOutput, true),
            ReadLine => (ConsoleInput, true),
            SysEnv => (Environment, true),
            SysArgs => (Arguments, true),
            SysPid => (ProcessId, true),
            ClockNow | ClockMonotonic => (Clock, true),
            _ => return None,
        };
        Some(NativeHostEffect { guard, complete })
    }
}
