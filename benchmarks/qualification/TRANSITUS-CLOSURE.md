# Clausura: narrow execution-closure evidence validator

`transitus_closure.py` cross-checks an external capture for three named
witnesses under both optimizer policies. It **does not run Flux**, modify
the execution census, attest broad execution closure or authorize T.13.
It reports absent, refused, duplicate, mixed, Preview and truncated positive
observations as unresolved.

```sh
# Expected to exit 1: show fixture digests, missing rows, and existing
# inventory boundaries without running an executable.
python3 -B benchmarks/qualification/transitus_closure.py --dry-run
python3 -B -m unittest discover -s benchmarks/qualification -p transitus_closure_test.py

# Check real captured evidence with the actual candidate artifact.
python3 -B benchmarks/qualification/transitus_closure.py \
  --binary /tmp/flux-release --build-receipt /tmp/flux-release.json \
  --candidate-revision "$CANDIDATE_FULL_SHA" --evidence /tmp/closure-capture.json
```

The build receipt uses the existing `flux-ferrum-build-v1` convention plus
its exact `cargo_features` array, including `backend-audit`. Use the real
clean locked release artifact and pinned Rust 1.85.0 from the intended
revision. The checker verifies the binary and receipt hashes. A supplied
capture/receipt attests what ran; verifying it is not independent signed
provenance or evidence that this tool executed the binary.

## External capture envelope

The top-level object has `schema: "flux-transitus-closure-evidence-v1"`,
`candidate_revision`, `binary_sha256`, `build_receipt_sha256` and
`observations`. Names and exact root-relative fixture paths:

| Case | Fixture | Work | VM eager publications |
| --- | --- | ---: | ---: |
| `query-stream-fold-packed` | `benchmarks/nucleus_ii/ready-in-query.flx` | 163 | 3 |
| `contextual-traversal` | `tests/fixtures/traversal/owned-contextual.flx` | 178 | 0 |
| `staged-once-generic` | `benchmarks/nucleus_ii/staged-once.flx` | 59 | 1 |

Capture **12** observations, one for every case × integer `optimize` 0/1 ×
`backend` `hir`/`vm`. Run from the repository root with a scrubbed Flux
environment, empty stdin, `NO_COLOR=1`, a new sidecar for each run, and
the candidate executable as the only binary. For each observation:

- Supply `case`, `optimize`, `backend`, the exact `fixture_sha256`, and
  `argv: ["--backend", backend, "profile", fixture]` without argv[0].
- Set and record `flux_settings`: `FLUX_OPTIMIZE` string 0/1,
  `FLUX_BACKEND_AUDIT_REFERENCE` `observe` (HIR) or `strict` (VM), and
  `FLUX_BACKEND_AUDIT_TRACE_LIMIT` string 256. The unique sidecar pathname
  in `FLUX_BACKEND_AUDIT` is the only Flux setting omitted from metadata.
- Preserve raw captured `stdout` and `stderr_profile` as UTF-8 JSON strings
  and the integer process `status`. Include the single complete schema-2
  sidecar object as `audit`, without rewriting counts or trace entries.

The HIR oracle must attest actual reference execution without delegation.
Explicit VM requires a complete, empty recursive-boundary trace and zero
HIR/fallback/root-driver/unsupported/refusal counters. Equal stdout alone
cannot prove callback scheduling: the query and traversal contracts check
owned demand, callback entries/returns and publications, ordered startup,
and the query's policy-dependent staged packed event. The B.12 generic
late-operand contract checks exactly five dense calls and zero packed
commits/replays, so a later B.13 activation path needs a different contract.
Output (including the exact signed zeros and once-only producer message),
logical work, and authored I/O must match the known fixture and both arms.

## Optional existing negative control

An optional `legacy_bridge_negative` object describes the known Probatio V
Preview callback bridge at `tests/fixtures/streams/opaque.flx` (not an
injected bridge on the new backend). Capture the plain CLI path with argv
consisting of that relative path only, `FLUX_REGISTRUM=1`, optimizer 1,
strict reference audit and trace bound 256. Its keys are `fixture_sha256`,
`argv`, `flux_settings` (all four settings, strings), `status`, `stdout`,
`stderr` and `audit`. The validator recognizes exactly one refusal at the
`stream.unary` callback under the machine's `stream.collect`, and only the
original `before` output. It can never fill a positive VM observation.
Missing optional negative evidence stays visible. The included Python
tests construct synthetic receipts only; they do not execute this control.

The unchanged source inventory is checked with the existing API. Its
reported mixed/unsupported scope boundaries include general dynamic
callables and contextual evidence, deferred native demand beyond the
reviewed query/stream/traversal cohorts, shape and effect continuations,
and unresolved operation families. These declarations are not a count of
distinct runtime failures. Other checked HIR families, malformed owned
transfers, deliberately injected bridge tests, entry routes beyond CLI
profile, performance and cross-platform execution must still be covered.
A zero tool exit certifies only the supplied **named** pairs; production
execution closure and cutover remain unresolved.

The reported `evidence_sha256` binds the raw supplied capture, not an
independently reproduced run. The optional envelope field
`"staged_contract": "b13-retained-negate"` selects B.13's separately
qualified named witness contract: five ordinary calls and zero staged
commits when optimization is off, three ordinary calls and one staged
commit when on. Omit it for the historical B.12 generic contract.
Both require one producer effect and forbid all ready replay and HIR
entries on the VM path.
