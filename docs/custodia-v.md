# Custodia V: native scoped input (E.01)

An embedder can return `OpenedInput::scoped(reader, byte_len, release)` from
`RuntimeInput::open` to attach a host-owned release obligation to an acquired
reader. For example, a file-backed cursor can use it to close its reader before
returning an external lease to the host.

Action construction and static checking still perform no open. Every force
opens independently; a failed open creates no release obligation. The reader
stays in native code. A program can return values produced by Arrow and text
operations but cannot retain the reader in a value, closure or action.

The reader is dropped before the host release callback and both are finished
before the action outcome is observed, including when `arrow.fold_until`
stops early. Typed failures, cancellation and exhausted execution resources
also drop the reader without invoking a Flux finalizer or replacing the
original diagnostic. The host callback must be bounded and infallible and
must not reenter Flux. The guarantee is ordinary Rust destruction and
unwinding, not recovery from process abort or an intentionally leaked host
reader. Existing `OpenedInput` struct literals remain supported.

This scope does not expose lexical resource regions or a general Flux
`bracket`. Fallible release, error precedence and language-level
finalization are separate work.
