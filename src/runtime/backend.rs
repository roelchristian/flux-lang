//! Scoped evaluator selection, independent of runtime quotas and host grants.

use std::cell::Cell;

/// Select the executor for an admitted Flux program.
///
/// Selection is orthogonal to source/HIR admission, optimization, host
/// capabilities and cancellation. The default is currently HIR; explicit
/// `Hir` remains a reference selection even if the default changes. The
/// `vm-only-qualification` build excludes reference execution and resolves
/// `Default` to `Vm`; explicit `Hir` and `Preview` are rejected at ingress.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum ExecutionBackend {
    /// Use the current production default (currently the reference evaluator).
    #[default]
    Default,
    /// Run the admitted graph on the reference evaluator without VM islands.
    Hir,
    /// Require verified VM ownership; report unsupported execution instead of
    /// starting or falling back to the recursive reference evaluator.
    Vm,
    /// Developer-only mixed execution using eligible verified VM regions.
    #[doc(hidden)]
    Preview,
}

#[derive(Clone, Copy)]
enum Request {
    Explicit(ExecutionBackend),
    Legacy(ExecutionBackend),
}

thread_local! {
    static REQUESTED: Cell<Option<Request>> = const { Cell::new(None) };
}

fn scoped<T>(request: Request, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<Request>);
    impl Drop for Restore {
        fn drop(&mut self) {
            REQUESTED.set(self.0);
        }
    }
    let _restore = Restore(REQUESTED.replace(Some(request)));
    run()
}

impl ExecutionBackend {
    /// Run with this selection on the current thread. Nested calls and
    /// unwinding restore the previous selection. Each execution captures the
    /// request at ingress; a nested host invocation cannot change the choice
    /// of its already-running parent. An explicit request, including
    /// `Default`, takes precedence over the legacy Registrum toggle.
    pub fn during<T>(self, run: impl FnOnce() -> T) -> T {
        scoped(Request::Explicit(self), run)
    }

    pub(super) fn during_registrum<T>(enabled: bool, run: impl FnOnce() -> T) -> T {
        if matches!(REQUESTED.get(), Some(Request::Explicit(_))) {
            return run();
        }
        let backend = if enabled { Self::Preview } else { Self::Hir };
        scoped(Request::Legacy(backend), run)
    }

    pub(super) fn selected() -> Self {
        let backend = match REQUESTED.get() {
            Some(Request::Explicit(backend) | Request::Legacy(backend)) => backend,
            None => Self::Default,
        };
        match backend {
            Self::Default if cfg!(feature = "vm-only-qualification") => Self::Vm,
            Self::Default => Self::Hir,
            backend => backend,
        }
    }

    pub(super) const fn requests_vm(self) -> bool {
        matches!(self, Self::Vm | Self::Preview)
    }
}
