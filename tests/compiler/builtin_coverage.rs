//! Registry completeness, derived from executable witnesses.
//!
//! Adding a runtime builtin requires an executable witness in the shared tables
//! or a reference below to an authoritative subsystem fixture.
use super::builtin_witnesses::*;
use flux_lang::builtins::{Availability, REGISTRY};
use std::collections::BTreeSet;

#[test]
fn every_runtime_registry_entry_has_a_strict_fixture() {
    let covered: BTreeSet<_> = [
        ARITHMETIC,
        LOGIC,
        RESULT_CONSTRUCTORS,
        ACTION_CONTEXTS,
        PURE_CONTEXTS,
        CANONICAL_SYMBOLIC,
        DERIVED_SCANS,
        COLLECTIONS,
        REDUCTIONS,
        RECORDS,
        TABLES,
        CSV_CODECS,
        DENSE_ARRAYS,
        MATHESIS,
        ALGEBRA,
        STATISTICA,
        TABULA_JOINS,
        TABULA_QUERY,
        TABULA_GROUPS,
        TABULA_WINDOWS_AND_METADATA,
        FLUXUS,
    ]
    .into_iter()
    .flat_map(|cases| cases.iter().map(|case| case.0))
    // Multi-batch execution fixture in data/tabula_exchange.rs.
    .chain(["arrow.fold", "arrow.fold_until"])
    // Both internal contraction dispatches are exercised in language/contractio.rs.
    .chain(["\0contractio.contract", "\0contractio.pair-map"])
    // Counted products and entry staging run in language/comprehensio_v.rs;
    // ordered intrinsic axis summation runs in language/derivatio.rs.
    .chain([
        "\0comprehensio.zip-product",
        "\0comprehensio.cartesian-product",
        "\0comprehensio.entries",
        "\0derivatio.sum-axes",
        "\0shape.bind-vector",
    ])
    // Internal checked dispatch for =.[.id] in language/clavis.rs (table and sequence).
    .chain(["df.distinctby"])
    .chain(
        EFFECTS
            .iter()
            .chain(STDLIB_05)
            .chain(RELATIONAL_06)
            .chain(ARRAYS_012)
            .copied(),
    )
    .chain(
        TABULA_EXCHANGE
            .iter()
            .flat_map(|(read, write, _)| [*read, *write]),
    )
    .collect();
    let registered: BTreeSet<_> = REGISTRY
        .iter()
        .filter(|entry| entry.availability == Availability::Runtime)
        .map(|entry| entry.canonical)
        .collect();
    let missing: Vec<_> = registered.difference(&covered).collect();
    let stale: Vec<_> = covered.difference(&registered).collect();
    assert!(
        missing.is_empty() && stale.is_empty(),
        "runtime builtins without executable witnesses: {missing:?}; witnesses without runtime registry entries: {stale:?}"
    );
}
