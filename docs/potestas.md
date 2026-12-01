# Potestas I: host grants in Rust embeddings

Use `Prepared::run_in_host` (or `hir_eval::run_in_host` for an
independently validated HIR input) to restrict a single execution. Supply
the host's file input, stdin, arguments and stdout in a `HostEnvironment`,
with an explicit `HostCapabilities` set. `HostCapabilities::default()`
and `HostCapabilities::NONE` grant nothing. For example, start with
`HostCapabilities::NONE.with(HostCapability::ConsoleOutput)` to allow
printing but disallow host reads. The `run_in_host_cancellation` variants
also accept a fatal host cancellation token.

| Grant | Suspended operations |
| --- | --- |
| `FileRead` | Text and table reads, Arrow folds, directory listing, existence/metadata probes |
| `FileWrite` | Text and table writes, directory creation |
| `ConsoleInput` | Read a line from the supplied input |
| `ConsoleOutput` | Print to the supplied writer |
| `Environment` | Read a process environment variable |
| `Arguments` | Read the supplied argument list |
| `ProcessId` | Read the current process ID, not launch subprocesses |

Grants are Rust values that Flux source cannot create or change. Operations
check the grant only when executed, before observing or modifying the host.
Imported aliases and composed actions go through the same checks. A grant
does not waive cancellation, I/O budgets, or the underlying host's access
restrictions. Denial is the existing typed `denied` I/O error where the
action has a result type (wrapped in `fileerr` or `dataio` for the codecs).
The infallible source signatures of `sys.args` and `sys.pid` have no typed
failure channel, so denial is a fatal diagnostic for those operations.

Existing execution entry points and the CLI are unchanged. The grant set
does not cover compiler module loading, other trusted Rust code, or host
presentation. This API is not an operating-system sandbox or per-path
permission system: allowlisting paths and controlling symlinks and process
resources are the embedder's responsibility. The injected reader controls
its reads only; when granted, metadata, directory operations, publication,
environment and process ID still use the current process host. The grant API does not provide network or process launch. Static
[action effect bounds](specification.md#checked-host-action-bounds) describe
possible requirements; they do not grant host authority.
