# Callable and composition consolidation

The second tranche replaces ten source files (71,671 bytes immediately before
this tranche) with four semantic families (68,207 bytes). It replaces duplicated
success harnesses, removes repeated identical route invocations, and combines two
equivalent pipeline assertions while retaining both syntax cases.

| Previous file | Authoritative owner |
| --- | --- |
| `callable_declarations.rs`, `abstractio_ii.rs` | `callables.rs`: declaration signatures, direct/counted/tuple application, module interfaces and operand ordering. Every surviving test keeps its name. |
| `abstractio.rs`, `compact_tacit.rs`, `nary_tacit.rs` | `callable_abstractions.rs`: anonymous construction, explicit arity, capture scope, saturation and callback provenance. Every test keeps its name. |
| `tacit.rs`, `tacit_first.rs` | `tacit.rs`: named tacit semantics, independent decimal/sample evidence, arity/type elaboration and syntax boundaries. Names are retained except the examples witness is now `checked_tacit_fixtures_have_their_expected_semantics`. |
| `compositio.rs`, `compositio_ii.rs`, `brevitas_pipelines.rs` | `composition.rs`: contextual composition/collection, explicitly composed heads and pipelines. Names are retained except the two multiline pipeline tests described below. |

All named witnesses remain except that
`a_multiline_source_is_ordinary_but_stage_operands_use_tacit_layout` and
`a_multiline_compact_body_still_separates_stages_with_semicolons` now share
`pipeline_delimiters_preserve_ordinary_sources_and_tacit_stages`. Its two labelled
source bodies retain both offside and parenthesized syntax, the same `+ 2z 3z`
ordinary source, the same square stage and exact `25` output. Thus 94 original
named tests become 93 named tests without reducing semantic inputs.

| Removed repeated work | Surviving assertion |
| --- | --- |
| `abstractio::run`'s canonical/default command distinction and the extra default run for each of two deferred-lookup constructors | At the baseline `canonical_flux()` calls `flux()` directly. These commands and generic policy were identical. Both constructors retain their exact empty result under both runtime policies; eager constructors still must reject the unfinished initializer. |
| `tacit::exact_tacit_and_explicit_forms_agree_on_a_deterministic_sample`'s second identical traversal per CLI runner | The explicit decimal expression still computes the reference for the identical large sentinel and 64 generated inputs. The tacit expression still must match every output, including the decimal-scale sentinel, through the shared policy helper, which independently verifies the graph then executes optimized and generic policies. |
| `tacit_first::verified`'s separate admission/introspection and four execution CLI processes | `accepts_with_policies` owns compile-once, optimized/generic, prepared/independently validated HIR success assertions. All eleven fixture instantiations remain, including the three generated affine definitions, 64-argument boundary and suspension checks. Dedicated public-interface and fault tests retain their CLI routes. |
| `abstractio::accepts`'s two success processes | `Fixture::accepts_with_policies` retains both optimizer policies and independent HIR evidence without subprocesses. Work-counter profiles, capture first-fault positions and failure-provenance CLI tests remain. |
| `compositio::modes`'s two ordinary execution processes per fixture | Shared policy assertions retain original and formatted sources. Formatter idempotence and the independent prefix-expansion oracle remain; when formatting returns identical bytes the second execution group is omitted. |
| Ordinary tacit literal fixture files and selectors/open-row success processes | The same sources and exact outputs now use the ordinary in-process `Fixture` helper. Module loading, REPL, formatter CLI, runtime error source locations and malformed-source route refusal remain on their existing paths. |

The removed direct subprocess traversals total 115 invocations by source-loop
inspection: 16 anonymous-callback success/alias invocations, 66 named-tacit
qualification helper invocations, 12 contextual-composition success invocations
and 21 ordinary/decimal tacit invocations. This is a static count, not a process
trace. The shared in-process helper deliberately retains optimizer and independent
HIR evidence; reducing process count does not mean deleting that qualification.

`consolidatio_brevitas.rs` remains the owner of its distinct cross-feature
interactions. Its combination of faults, aliases, demand and compact forms is not
demonstrably subsumed by the isolated callable and composition witnesses, so this
tranche makes no further deletions there.

Validation commands:

```sh
cargo test --locked --test language callables::
cargo test --locked --test language callable_abstractions::
cargo test --locked --test language tacit::
cargo test --locked --test language composition::
```

No VM ownership, resource limit, source-position first-fault, work-accounting,
module-interface or independent numeric witness is weakened by this tranche.
