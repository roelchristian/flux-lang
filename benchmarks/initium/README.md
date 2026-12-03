# Initium (0.99.01): executed startup schedule

The first Transitus increment moves root binding startup onto a checked
schedule when the developer Registrum VM is enabled and the full verified
scalar image owns every initializer. There must be at least one initializer;
every initializer's checked return must be scalar. The call graph remains
restricted by full-image admission. A partial image, an early contextual
callable (outside that image), or a callable-valued initializer leaves startup
on the reference driver before any execution charges or host activity.
Reference startup can still enter already-supported VM islands.

The schedule verifies lexical slot order; its initializer function IDs are
joined separately to the full image's global owners and authored bodies.
Root installation uses those lexical destinations, not the image's
initializer-only global index. Shells use the existing native constructor.
The driver reserves each slot, enters the initializer directly through
the verified machine, and publishes only after a successful return. Any
reference expression evaluation during a claim is an invariant violation.
This claim ends before root entry evaluation and force. HIR remains the
default, and this is not whole-program VM qualification.

Reproduce on a debug or release build with the developer opt-in:

```sh
cargo test --locked --lib initium
cargo test --locked --lib compiler::hir::executable::startup
FLUX_REGISTRUM=1 FLUX_EXECUTION_METRICS=1 cargo run --locked -- phases benchmarks/initium/main.flx
FLUX_REGISTRUM=1 cargo run --locked -- benchmarks/initium/main.flx
```

The imported module initializes its offset before the root initializer calls
the imported function. The fixture prints `42`; the phases report records two
initializer entries, returns and publications, one installed callable shell,
and a reference-owned root action. The existing schema-2 sidecar is unchanged;
its HIR dispatch count alone cannot prove that `Eval::eval` was never entered.
Ordered startup transitions and a fail-fast reference entry check establish
that edge independently of sidecar classification.
