//! Rust-issued authority for suspended host effects.

/// One class of host interaction. Pure path manipulation and codecs do not
/// require grants. Reading the process ID does not grant process creation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostCapability {
    FileRead = 1 << 0,
    FileWrite = 1 << 1,
    ConsoleInput = 1 << 2,
    ConsoleOutput = 1 << 3,
    Environment = 1 << 4,
    Arguments = 1 << 5,
    ProcessId = 1 << 6,
    Clock = 1 << 7,
}

impl HostCapability {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::FileRead => "file read",
            Self::FileWrite => "file write",
            Self::ConsoleInput => "console input",
            Self::ConsoleOutput => "console output",
            Self::Environment => "environment",
            Self::Arguments => "arguments",
            Self::ProcessId => "process ID",
            Self::Clock => "clock",
        }
    }

    pub(crate) fn diagnostic(self) -> String {
        format!("host capability denied: {}", self.name())
    }
}

/// Grants for one runtime invocation, issued by trusted Rust code rather than
/// a Flux value. Default is empty; existing unrestricted entry points do not
/// use this default. These are operation-class permissions, not path scoping.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HostCapabilities(u16);

impl HostCapabilities {
    pub const NONE: Self = Self(0);
    pub const ALL: Self = Self((1 << 8) - 1);

    #[must_use]
    pub const fn with(self, capability: HostCapability) -> Self {
        Self(self.0 | capability as u16)
    }

    #[must_use]
    pub const fn without(self, capability: HostCapability) -> Self {
        Self(self.0 & !(capability as u16))
    }

    pub const fn allows(self, capability: HostCapability) -> bool {
        self.0 & capability as u16 != 0
    }

    pub(crate) fn denial(
        self,
        capability: HostCapability,
        subject: &str,
    ) -> Option<crate::host_fault::IoFault> {
        let denied = !self.allows(capability);
        #[cfg(feature = "backend-audit")]
        crate::hir_eval::record_authority_guard(denied);
        denied.then(|| {
            crate::host_fault::IoFault::details(
                crate::host_fault::IoKind::Denied,
                subject,
                capability.diagnostic(),
            )
        })
    }
}

/// Borrowed services and grants supplied for one checked program execution.
/// Input and console are injected. Granted metadata, directory, write,
/// environment and process ID operations still use the current process host.
pub struct HostEnvironment<'a> {
    /// File service, optionally implementing the clock observation methods.
    pub files: &'a mut dyn crate::RuntimeInput,
    pub stdin: &'a mut dyn std::io::BufRead,
    pub arguments: &'a [String],
    pub stdout: &'a mut dyn std::io::Write,
    pub capabilities: HostCapabilities,
}
