# Concordia V: candidate evidence infrastructure

This is Transitus B T.B.19 infrastructure, not production qualification.
It does not change the default backend, the ordinary Linux CI workflow or
the B.15 performance harness. Do not use a successful capture or summary
as permission to perform T.13.

## On-demand runner matrix

GitHub registers this manual workflow only after its file is on the
repository's default branch. An open draft or a candidate SHA does not
register it. Once registered, dispatch **Concordia V candidate evidence**
from a trusted repository revision containing the workflow and checker,
at the same collector revision as the candidate. Supply the candidate's full
lowercase Git SHA, not a branch or tag. The candidate itself must contain the
collector. The workflow runs repository code, so only dispatch against a
candidate trusted for that purpose. It does not run automatically on PRs
or use checkout credentials or repository secrets to build it.

| Job | GitHub Actions runner | Required Rust host |
| --- | --- | --- |
| Linux x64 | `ubuntu-24.04` | `x86_64-unknown-linux-gnu` |
| Windows x64 | `windows-2022` | `x86_64-pc-windows-msvc` |
| Apple Silicon macOS | `macos-15` | `aarch64-apple-darwin` |

Runner labels are [documented by GitHub](https://docs.github.com/en/actions/reference/runners/github-hosted-runners).
A label alone is not proof: the collector checks system, actual
architecture, full checkout SHA, clean tracked tree, and the pinned Rust
1.85.0 host and compiler commit. Cargo uses that resolved compiler,
no compiler wrappers, and a fresh explicit target directory and host target.
The platform record names the workflow run **and** attempt and binds the
collector by digest. The Cargo manifest, lockfile, and source probes are
bound to the candidate's tracked Git blobs, with LF checkout bytes pinned
on Windows too. Each subprocess records the digest of the source file actually
copied for execution, if any, and of the bytes passed on stdin. The reducer
reads the expected blob hashes from a separate candidate checkout; it
does not execute code from that checkout. A missing, cancelled, or failed
platform, or a missing candidate input checkout, cannot pass.

Each platform keeps separate locked release builds with no default
features and with `backend-audit`. It runs formatting, strict Clippy and
the all-target correctness suites under both optimization settings in
both configurations. Full-suite logs must also show positive independent
HIR admission, current host grants/cancellation, nested host execution and
native-stack stress tests. Explicit HIR and VM subprocess probes exercise
the CLI, checked-input alias, profiling, phases and the piped REPL, as well
as file/console cleanup and the composed traversal, query/stream/fold and
staged numerical witnesses. They check exact expected status and output,
logical accounting where exposed, and an independent strict audit for
audit-enabled executions. The ordinary binary must not write audit rows.
Probes preserve raw output and audit data; the checker re-reads them
and rejects changed hashes.

The probes depend on integrated HIR and explicit VM selection (T.B.02),
startup and root ownership, the host continuations, and staged numerical
execution. Before those paths and execution closure land, expect named
refusals or incomplete evidence rather than a passing matrix. Missing
evidence is not a pass. The collector still writes a record and any raw evidence available
when a check fails. The aggregate checks the actual matrix job result in
addition to verifying that all expected artifacts, command logs and
binary digests agree. This is an engineering evidence checker, not a
cryptographic attestation that an untrusted candidate ran honestly.

## Artifacts and performance boundary

Each `concordia-PLATFORM-ATTEMPT` artifact contains the run-specific platform
record, command logs, audit rows, both release binaries and
`ordinary-build.json` / `audit-build.json`. Those two build identities
use the Mensura receipt fields. The B.14 closure validator and current
B.15 timing harness require additional Ferrum build metadata. The
integrated collector must emit a trusted common build manifest (or both
validated receipts) for the same **audit** binary before those tools can
certify the release comparison. Do not fabricate omitted metadata or
substitute the ordinary binary or a different build with the same version. After downloading on Linux or macOS, you may need
to restore the execution bit on the extracted binary; this does not change
its SHA-256. For matrix evidence, rerun all platform jobs in one attempt;
earlier attempts must not fill missing artifacts.

Workflow artifacts request 45 days of retention, subject to repository
limits. Archive the exact candidate, workflow run and attempt, runner and
toolchain metadata, binary and input digests, raw logs, audits, and
measurement receipts before expiration. The archive must remain available
through B.20 review and the entire post-cutover stabilization period;
GitHub artifact retention alone is not that guarantee.

Concordia does **not** collect timing or peak process memory. The summary
explicitly marks them absent or unsupported. Flux's tracked memory is not
process RSS. Future B.19 qualification must use platform-local, documented
process memory evidence: for example, the Linux and Darwin `ru_maxrss`
conventions have different units, and Windows peak working set is reported
through a different OS counter. The checker neither converts nor treats
these as interchangeable. B.15–B.18 and independent B.20 evidence remain
required.

The summary's `correctness_evidence_complete` field describes only the
enumerated checks. `functional_closure` and `release_qualification` remain
`not_evaluated`, and `cutover_eligible` remains false, even when these
checks all pass.

Run the collector's tests from the repository root:

    python3 -B -m unittest discover -s tools -p test_concordia_v.py

After downloading the named artifacts from one run/attempt, check out the
exact candidate into a separate worktree and supply the actual matrix
outcome. An arbitrary path or manually stated status is not CI proof:

    git worktree add --detach concordia-candidate FULL_SHA
    python3 -B tools/concordia_v.py check --candidate FULL_SHA --run RUN_ID.ATTEMPT \
      --matrix-result success --candidate-root concordia-candidate \
      --from-dir collected --out concordia-summary.json
