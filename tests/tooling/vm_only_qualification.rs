//! A separate qualification artifact must run without a recursive dispatcher.
//! These tests do not confer general lowering or release qualification.
use crate::support::{configure_execution, flux, TempDir};
use flux_lang::{run_source_with_options, ExecutionBackend, RuntimeOptions};

// Programme C's manifest pins this documented layout exception.
const CLOSED: &str = include_str!("../../benchmarks/transitus/closed-root.flx");
const SUSPENSION: &str =
    include_str!("../../benchmarks/qualification/transitus/ordinary-suspension.flx");
const UNOWNED: &str =
    include_str!("../fixtures/consummatio/unowned-nested-result-column-entry.flx");

#[test]
fn vm_only_qualification_embedding_default_and_explicit_vm_use_owned_execution() {
    for optimize in [false, true] {
        for (source, status, stdout) in [
            (include_str!("../fixtures/consummatio/preview-stream-demand.flx"), 0, ""),
            (
                include_str!("../fixtures/consummatio/contextual-action-map.flx"),
                0,
                "constructed\nsource\n7\nsource\n7\nsource\n10\n",
            ),
            (
                include_str!("../fixtures/consummatio/dynamic-action-map-bind.flx"),
                0,
                "constructed\nsource\nnext\n14\nsource\nnext\n14\n",
            ),
            (
                include_str!("../fixtures/consummatio/nominal-map.flx"),
                0,
                "5\n3\n(key, 4, 5)\n10\n(value, 5, 6)\n5\n(key, 4, 5)\n?1 8\n20\n(ref, 5, 6)\n",
            ),
            (
                include_str!("../fixtures/consummatio/nominal-methods.flx"),
                0,
                include_str!("../fixtures/consummatio/nominal-methods.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/witnessed-method-references.flx"),
                0,
                include_str!("../fixtures/consummatio/witnessed-method-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/witnessed-method-calls.flx"),
                0,
                include_str!("../fixtures/consummatio/witnessed-method-calls.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/witnessed-composed-methods.flx"),
                0,
                include_str!("../fixtures/consummatio/witnessed-composed-methods.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/eager-map-reference.flx"),
                0,
                "[2 5]\n?1 4\n?0\nok 9\nerr err\n[[3] [5 7]]\n#{b : 3; a : 2}\n[2 1]\n",
            ),
            (
                include_str!("../fixtures/consummatio/lexical-action-map-reference.flx"),
                0,
                "constructed\nsource\n7\nsource\n7\nsource\n8\nsource\n9\n?1 4\n[5 7]\n",
            ),
            (
                include_str!("../fixtures/consummatio/native-action-map.flx"),
                0,
                "constructed\nsource\n7\nsource\n7\nsource\n9\nsource\n11\n",
            ),
            (
                include_str!("../fixtures/consummatio/deferred-action-map-callback.flx"),
                0,
                "constructed\nouter\nsource\n7\nouter\nsource\n7\n",
            ),
            (
                include_str!("../fixtures/consummatio/dense-map.flx"),
                0,
                "array [0] []\narray [2] [2 10]\narray [3 2] [2 5 3 6 4 7]\narray [2] [12 24]\narray [2] [14 18]\n",
            ),
            (
                include_str!("../fixtures/consummatio/scalar-lifts.flx"),
                0,
                "([24 44 25 45], [24 26], [2 4], [4 5], [])\n([1 3], [2 -4])\n[cx(1, -2) cx(3, 4)]\n",
            ),
            (
                include_str!("../fixtures/consummatio/closed-record-calls.flx"),
                0,
                "{flag := 1b; id := 8}\n{flag := 0b; id := 9}\n{flag := 1b; id := 11}\n{flag := 0b; id := 12}\n{flag := 1b; id := 13}\n",
            ),
            (
                include_str!("../fixtures/transitus/structural.flx"),
                0,
                "(19, 22, 24)\n24/5\n",
            ),
            (
                include_str!("../fixtures/consummatio/effect-bound-forwarding.flx"),
                0,
                "2\nfrom the plan\n7\nfrom the plan\n7\n",
            ),
            (
                include_str!("../fixtures/consummatio/closed-composed-effect-bounds.flx"),
                0,
                "?0\nerr kept\n",
            ),
            (
                include_str!("../fixtures/consummatio/structured-escapes.flx"),
                0,
                include_str!("../fixtures/consummatio/structured-escapes.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/structured-dictionaries.flx"),
                0,
                "(1b, 0b, 0b)\n#{{id := 1; flag := 0b} : {count := 7; label := one}; {flag := 1b; id := 2} : {label := two; count := 8}}\n",
            ),
            (
                include_str!("../fixtures/consummatio/nominal-record-updates.flx"),
                0,
                "(4, 9, 10, kept)\n(12, 4)\n",
            ),
            (
                include_str!("../fixtures/consummatio/nested-open-record-updates.flx"),
                0,
                include_str!("../fixtures/consummatio/nested-open-record-updates.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/bundled-record-edits.flx"),
                0,
                include_str!("../fixtures/consummatio/bundled-record-edits.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/nested-optional-record-updates.flx"),
                0,
                include_str!("../fixtures/consummatio/nested-optional-record-updates.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/tacit-norm.flx"),
                0,
                "(8, -8, 1/8, 1.728, 8)\n(5, 5)\narray [1] [5]\n",
            ),
            (
                include_str!("../fixtures/consummatio/numeric-reduction-instances.flx"),
                0,
                include_str!("../fixtures/consummatio/numeric-reduction-instances.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/constrained-reductions.flx"),
                0,
                include_str!("../fixtures/consummatio/constrained-reductions.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/math-reference-instances.flx"),
                0,
                include_str!("../fixtures/consummatio/math-reference-instances.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/retained-arithmetic.flx"),
                0,
                include_str!("../fixtures/consummatio/retained-arithmetic.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/numeric-callable-returns.flx"),
                0,
                include_str!("../fixtures/consummatio/numeric-callable-returns.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/tacit-captured-fork.flx"),
                0,
                include_str!("../fixtures/consummatio/tacit-captured-fork.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/lexical-closure-values.flx"),
                0,
                include_str!("../fixtures/consummatio/lexical-closure-values.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/lexical-closure-record-effects.flx"),
                0,
                include_str!("../fixtures/consummatio/lexical-closure-record-effects.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/empty-optional-values.flx"),
                0,
                include_str!("../fixtures/consummatio/empty-optional-values.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/empty-optional-projections.flx"),
                0,
                include_str!("../fixtures/consummatio/empty-optional-projections.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/eager-residual-callables.flx"),
                0,
                include_str!("../fixtures/consummatio/eager-residual-callables.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/scoped-callable-aliases.flx"),
                0,
                include_str!("../fixtures/consummatio/scoped-callable-aliases.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/captured-window-reducers.flx"),
                0,
                include_str!("../fixtures/consummatio/captured-window-reducers.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/eager-captured-callables.flx"),
                0,
                include_str!("../fixtures/consummatio/eager-captured-callables.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/open-keyed-rows.flx"),
                0,
                include_str!("../fixtures/consummatio/open-keyed-rows.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/open-keyed-callables.flx"),
                0,
                include_str!("../fixtures/consummatio/open-keyed-callables.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/open-field-references.flx"),
                0,
                include_str!("../fixtures/consummatio/open-field-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/open-optional-projections.flx"),
                0,
                include_str!("../fixtures/consummatio/open-optional-projections.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/retained-projection-bundles.flx"),
                0,
                include_str!("../fixtures/consummatio/retained-projection-bundles.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/attached-keyed-pipeline.flx"),
                0,
                include_str!("../fixtures/consummatio/attached-keyed-pipeline.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/attached-keyed-join.flx"),
                0,
                include_str!("../fixtures/consummatio/attached-keyed-join.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/attached-keyed-hole.flx"),
                0,
                include_str!("../fixtures/consummatio/attached-keyed-hole.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/action-stream-fold-callback.flx"),
                0,
                "source\n6\n",
            ),
            (
                include_str!("../fixtures/consummatio/action-sequence-map-callback.flx"),
                0,
                "source\n[2 5]\nsource\n[]\n",
            ),
            (
                include_str!("../fixtures/consummatio/dense-pairwise.flx"),
                0,
                "array [2 3] [13 14 15 23 24 25]\narray [2 3] [13 14 15 23 24 25]\narray [0] []\narray [2] [71 72]\narray [2] [6 6]\n",
            ),
            (
                include_str!("../fixtures/consummatio/dense-references.flx"),
                0,
                include_str!("../fixtures/consummatio/dense-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/dense-cell-map.flx"),
                0,
                "array [2] [3 3]\narray [2 2] [array [2] [1 2] array [2] [2 3] array [2] [4 5] array [2] [5 6]]\narray [2] [array [3] [1 2 3] array [3] [4 5 6]]\narray [2] [0 0]\narray [2 0] []\n",
            ),
            (
                include_str!("../fixtures/consummatio/dense-multi-input.flx"),
                0,
                "array [2 2] [23 23 23 23]\narray [2 2] [231 231 231 231]\narray [2 1 2] [134 135 234 235]\narray [0] []\n",
            ),
            (
                include_str!("../fixtures/consummatio/aligned-multi-input.flx"),
                0,
                "[135 246]\narray [2 2] [135 145 235 245]\n37\n[]\n",
            ),
            (
                include_str!("../fixtures/consummatio/dense-native-kernels.flx"),
                0,
                "array [2 2] [1 2 2 3]\n?1 array [2] [2 1]\n?0\n?1 array [3] [2 1 3]\narray [] [14]\narray [2] [4 7]\n",
            ),
            (
                include_str!("../fixtures/consummatio/dense-axis-reductions.flx"),
                0,
                "array [] [?1 1324]\narray [] [1234]\narray [2] [1b 1b]\narray [2] [?0 ?0]\narray [2] [7 7]\narray [0] []\narray [] [10]\narray [2] [4 6]\n",
            ),
            (
                include_str!("../fixtures/consummatio/reduction-overloads.flx"),
                0,
                include_str!("../fixtures/consummatio/reduction-overloads.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/reduction-references.flx"),
                0,
                include_str!("../fixtures/consummatio/reduction-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/join-references.flx"),
                0,
                include_str!("../fixtures/consummatio/join-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/selection-references.flx"),
                0,
                include_str!("../fixtures/consummatio/selection-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/group-references.flx"),
                0,
                include_str!("../fixtures/consummatio/group-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/reshape-references.flx"),
                0,
                include_str!("../fixtures/consummatio/reshape-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/eager-control.flx"),
                0,
                include_str!("../fixtures/consummatio/eager-control.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/explicit-pipelines.flx"),
                0,
                include_str!("../fixtures/consummatio/explicit-pipelines.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/dense-geometry.flx"),
                0,
                "array [2] [1 5]\n?1 2\n?0\n?0\n6\narray [3 2] [1 4 2 5 3 6]\narray [0 2] []\n",
            ),
            (
                include_str!("../fixtures/consummatio/dense-single-axis.flx"),
                0,
                "array [2] [?1 13 ?1 24]\narray [2] [1b 1b]\narray [3 2] [7 7 71 72 713 724]\narray [2 2] [1 13 2 24]\narray [2 2] [1 2 4 6]\narray [2] [4 6]\narray [2] [?0 ?0]\narray [2 1] [7 7]\n",
            ),
            (
                include_str!("../fixtures/consummatio/dense-derived-contraction.flx"),
                0,
                "array [2 2] [?1 -20 ?1 -24 ?1 -41 ?1 -48]\narray [] [?1 -28]\narray [2 2] [?0 ?0 ?0 ?0]\n",
            ),
            (
                include_str!("../fixtures/consummatio/indexed-sequences.flx"),
                0,
                "[2 3 1 4]\n[2 4 3 1]\n[[3 2] [2 4] [4 1]]\n[]\n?1 [1 2 2]\n?0\n",
            ),
            (
                include_str!("../fixtures/consummatio/staged-window-mapping.flx"),
                0,
                "[3 5 7 9]\n[3 7 5]\n[1 3 6]\n[6 5 3]\n[]\n[3 3]\n",
            ),
            (
                include_str!("../fixtures/consummatio/window-references.flx"),
                0,
                include_str!("../fixtures/consummatio/window-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/terminal-references.flx"),
                0,
                include_str!("../fixtures/consummatio/terminal-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/generic-stream-construction.flx"),
                0,
                include_str!("../fixtures/consummatio/generic-stream-construction.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/abstract-query-plans.flx"),
                0,
                include_str!("../fixtures/consummatio/abstract-query-plans.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/residual-query-plans.flx"),
                0,
                include_str!("../fixtures/consummatio/residual-query-plans.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/residual-table-operations.flx"),
                0,
                include_str!("../fixtures/consummatio/residual-table-operations.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/inherited-row-closures.flx"),
                0,
                include_str!("../fixtures/consummatio/inherited-row-closures.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/residual-table-materialization.flx"),
                0,
                include_str!("../fixtures/consummatio/residual-table-materialization.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/residual-callable-templates.flx"),
                0,
                include_str!("../fixtures/consummatio/residual-callable-templates.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/residual-table-extension.flx"),
                0,
                include_str!("../fixtures/consummatio/residual-table-extension.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/residual-extension-callables.flx"),
                0,
                include_str!("../fixtures/consummatio/residual-extension-callables.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/residual-native-prefixes.flx"),
                0,
                include_str!("../fixtures/consummatio/residual-native-prefixes.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/forced-native-table-inputs.flx"),
                0,
                include_str!("../fixtures/consummatio/forced-native-table-inputs.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/residual-slice-prefixes.flx"),
                0,
                include_str!("../fixtures/consummatio/residual-slice-prefixes.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/empty-column-result-types.flx"),
                0,
                include_str!("../fixtures/consummatio/empty-column-result-types.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/control-record-layouts.flx"),
                0,
                include_str!("../fixtures/consummatio/control-record-layouts.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/control-table-layouts.flx"),
                0,
                include_str!("../fixtures/consummatio/control-table-layouts.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/absent-table-rows.flx"),
                0,
                include_str!("../fixtures/consummatio/absent-table-rows.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/absent-table-columns.flx"),
                0,
                include_str!("../fixtures/consummatio/absent-table-columns.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/empty-table-materializers.flx"),
                0,
                include_str!("../fixtures/consummatio/empty-table-materializers.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-table-from-nil.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-table-from-nil.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/selected-table-operands.flx"),
                0,
                include_str!("../fixtures/consummatio/selected-table-operands.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/returned-empty-extensions.flx"),
                0,
                include_str!("../fixtures/consummatio/returned-empty-extensions.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/recovered-table-operands.flx"),
                0,
                include_str!("../fixtures/consummatio/recovered-table-operands.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/fallible-table-operands.flx"),
                0,
                include_str!("../fixtures/consummatio/fallible-table-operands.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/propagated-table-operands.flx"),
                0,
                include_str!("../fixtures/consummatio/propagated-table-operands.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/passive-table-operand-reads.flx"),
                0,
                include_str!("../fixtures/consummatio/passive-table-operand-reads.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/composed-nil-extension-columns.flx"),
                0,
                include_str!("../fixtures/consummatio/composed-nil-extension-columns.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/empty-query-mappers.flx"),
                0,
                include_str!("../fixtures/consummatio/empty-query-mappers.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/verified-query-mapper-chains.flx"),
                0,
                include_str!("../fixtures/consummatio/verified-query-mapper-chains.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/live-absent-query-filter.flx"),
                0,
                include_str!("../fixtures/consummatio/live-absent-query-filter.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/live-symbolic-optional-tag-filter.flx"),
                0,
                include_str!("../fixtures/consummatio/live-symbolic-optional-tag-filter.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/live-symbolic-select-anchor.flx"),
                0,
                include_str!("../fixtures/consummatio/live-symbolic-select-anchor.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/live-symbolic-query-select.flx"),
                0,
                include_str!("../fixtures/consummatio/live-symbolic-query-select.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/query-reshape-empty-inputs.flx"),
                0,
                include_str!("../fixtures/consummatio/query-reshape-empty-inputs.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/growing-symbolic-reshape.flx"),
                0,
                include_str!("../fixtures/consummatio/growing-symbolic-reshape.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/absent-query-reshape.flx"),
                0,
                include_str!("../fixtures/consummatio/absent-query-reshape.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-profile-reference.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-profile-reference.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-terminals.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-terminals.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-stage-graphs.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-stage-graphs.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/staged-live-symbolic-query.flx"),
                0,
                include_str!("../fixtures/consummatio/staged-live-symbolic-query.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-named-flow.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-named-flow.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-run-formals.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-run-formals.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/passive-symbolic-query-profile.flx"),
                0,
                include_str!("../fixtures/consummatio/passive-symbolic-query-profile.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/passive-symbolic-table-packages.flx"),
                0,
                include_str!("../fixtures/consummatio/passive-symbolic-table-packages.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/passive-symbolic-table-extraction.flx"),
                0,
                include_str!("../fixtures/consummatio/passive-symbolic-table-extraction.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/read-only-symbolic-table-formals.flx"),
                0,
                include_str!("../fixtures/consummatio/read-only-symbolic-table-formals.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/passive-symbolic-package-read.flx"),
                0,
                include_str!("../fixtures/consummatio/passive-symbolic-package-read.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/fused-symbolic-query-graph.flx"),
                0,
                include_str!("../fixtures/consummatio/fused-symbolic-query-graph.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-closed-suffix.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-closed-suffix.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-aggregate.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-aggregate.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-curried-summaries.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-curried-summaries.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-live-unary.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-live-unary.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-live-joins.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-live-joins.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-nominal-peers.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-nominal-peers.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-nominal-continuations.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-nominal-continuations.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-table-reader-arguments.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-table-reader-arguments.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-table-reader-applications.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-table-reader-applications.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-table-reader-returned-closure.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-table-reader-returned-closure.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-live-aggregate.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-live-aggregate.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/first-class-query-closed-stages.flx"),
                0,
                include_str!("../fixtures/consummatio/first-class-query-closed-stages.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/first-class-query-symbolic-stages.flx"),
                0,
                include_str!("../fixtures/consummatio/first-class-query-symbolic-stages.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/first-class-query-stored-bundles.flx"),
                0,
                include_str!("../fixtures/consummatio/first-class-query-stored-bundles.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-returned-sort-prefix.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-returned-sort-prefix.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-returned-sort-block.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-returned-sort-block.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-returned-sort-mixed.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-returned-sort-mixed.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/first-class-query-tuple-constructors.flx"),
                0,
                include_str!("../fixtures/consummatio/first-class-query-tuple-constructors.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-filter-projections.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-filter-projections.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-named-re-sources.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-named-re-sources.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-returned-sort-round-trip.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-returned-sort-round-trip.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-composed-applications.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-composed-applications.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-explain-cold.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-explain-cold.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/first-class-symbolic-table-readers.flx"),
                0,
                include_str!("../fixtures/consummatio/first-class-symbolic-table-readers.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-join-branches.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-join-branches.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-materialized-sources.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-materialized-sources.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-ordinary-branches.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-ordinary-branches.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-reshape-composition.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-reshape-composition.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/live-symbolic-query-reshape-input.flx"),
                0,
                include_str!("../fixtures/consummatio/live-symbolic-query-reshape-input.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/live-symbolic-query-reshape-composition.flx"),
                0,
                include_str!("../fixtures/consummatio/live-symbolic-query-reshape-composition.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-zero-limit-forms.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-zero-limit-forms.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/shared-query-mapper-routes.flx"),
                0,
                include_str!("../fixtures/consummatio/shared-query-mapper-routes.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-select.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-select.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/tuple-symbolic-query-limits.flx"),
                0,
                include_str!("../fixtures/consummatio/tuple-symbolic-query-limits.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/optional-empty-extension-columns.flx"),
                0,
                include_str!("../fixtures/consummatio/optional-empty-extension-columns.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/staged-symbolic-query-limit.flx"),
                0,
                include_str!("../fixtures/consummatio/staged-symbolic-query-limit.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/symbolic-query-plans.flx"),
                0,
                include_str!("../fixtures/consummatio/symbolic-query-plans.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/empty-query-materialization.flx"),
                0,
                include_str!("../fixtures/consummatio/empty-query-materialization.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/retained-query-filter.flx"),
                0,
                include_str!("../fixtures/consummatio/retained-query-filter.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/empty-column-producers.flx"),
                0,
                include_str!("../fixtures/consummatio/empty-column-producers.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/retained-predicate-producers.flx"),
                0,
                include_str!("../fixtures/consummatio/retained-predicate-producers.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/residual-optional-results.flx"),
                0,
                include_str!("../fixtures/consummatio/residual-optional-results.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/mixed-table-carriers.flx"),
                0,
                include_str!("../fixtures/consummatio/mixed-table-carriers.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/deferred-plan-references.flx"),
                0,
                include_str!("../fixtures/consummatio/deferred-plan-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/row-references.flx"),
                0,
                include_str!("../fixtures/consummatio/row-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/transport-references.flx"),
                0,
                include_str!("../fixtures/consummatio/transport-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/context-bind-traverse-references.flx"),
                0,
                include_str!("../fixtures/consummatio/context-bind-traverse-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/context-application-references.flx"),
                0,
                include_str!("../fixtures/consummatio/context-application-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/sequence-products.flx"),
                0,
                "[(1, a, 0b) (2, b, 1b)]\n[(1, a, 0b) (1, b, 0b) (2, a, 0b) (2, b, 0b)]\n[(1, t, 1b)]\n[(1, t, 1b)]\n[]\n[(x, 1) (y, 2)]\n",
            ),
            (
                include_str!("../fixtures/consummatio/generic-sequence-kernels.flx"),
                0,
                "[(1, t, 1b)]\n[(u, 2, 0b)]\n[(1, x, 1b) (1, y, 1b) (2, x, 1b) (2, y, 1b)]\n[[2 3] [3 4]]\n[[hi there]]\n?1 [b a]\n[2 4]\n",
            ),
            (
                include_str!("../fixtures/consummatio/polymorphic-startup.flx"),
                0,
                "[(1, a, 1b) (2, a, 1b)]\n[(a, 4, 0b)]\n[[1 2] [2 3]]\n[[a b]]\nok\n8\n",
            ),
            (
                include_str!("../fixtures/consummatio/polymorphic-aggregates.flx"),
                0,
                "saved\n2\n(4, pair)\n(5, record)\n1\n1\n[[1 2] [2 3]]\n[[a b]]\n",
            ),
            (
                include_str!("../fixtures/consummatio/passive-contexts.flx"),
                0,
                "(?1 4, ?1 (4, x))\n(?1 (), ?0)\n(err missing, ok 3)\n(?1 [1 2], ?0)\n(err inner, err first, ([2 4], [first second]))\n([[1 3] [1 4] [2 3] [2 4]], [1 2 3])\n([a b c], [one])\n",
            ),
            (
                include_str!("../fixtures/consummatio/partial-contexts.flx"),
                0,
                "(?1 9, ?1 2)\n(?1 3, ?0, ?0)\n(0, 5)\n(?1 2, ?0)\n(ok 5, err failure)\n(ok 5, err marked failure)\n",
            ),
            (
                include_str!("../fixtures/consummatio/partial-applicative.flx"),
                0,
                "(?1 5, ?0, ?0)\n(ok 9, err function, err right)\n(?1 7, ?1 7)\n(?0, ?0)\n(ok 0, err left, err right)\n",
            ),
            (
                include_str!("../fixtures/consummatio/sequence-applicative.flx"),
                0,
                "[3 5 4 8]\n([], [])\n[4 3 5 4]\n[4 5 5 6]\n([], [])\n",
            ),
            (
                include_str!("../fixtures/consummatio/sequence-traversal.flx"),
                0,
                "[[1 2] [1 12] [11 2] [11 12]]\n[[]]\n[[3] [13]]\n?1 [4 6]\nok [5 7]\n([], ?0, err stop)\n",
            ),
            (
                include_str!("../fixtures/consummatio/native-structural-traversal.flx"),
                0,
                include_str!("../fixtures/consummatio/native-structural-traversal.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/nominal-structure-references.flx"),
                0,
                include_str!("../fixtures/consummatio/nominal-structure-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/polymorphic-structures.flx"),
                0,
                include_str!("../fixtures/consummatio/polymorphic-structures.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/structural-scan.flx"),
                0,
                "([9 10 12 15], [9 10 12 15])\n([2], [2])\n",
            ),
            (
                include_str!("../fixtures/consummatio/ordered-authored.flx"),
                0,
                include_str!("../fixtures/consummatio/ordered-authored.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/witnessed-traversal.flx"),
                0,
                include_str!("../fixtures/consummatio/witnessed-traversal.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/scalar-math.flx"),
                0,
                "(-3, 2, 1/2)\n(0, 3, 2)\n(720, 15, (8, 6), [2 2 3 5], 1b)\n(ok 2, err range, err range)\n(17, [2 6], [1 0 -1])\n[0]\n",
            ),
            (
                include_str!("../fixtures/consummatio/lifted-math.flx"),
                0,
                "([4 2], [4 2])\n([4 5], [0 0], [])\narray [2 2] [0 4 3 5]\n(array [2 1] [4 5], array [1 2] [3 5])\n[6 24 120]\n",
            ),
            (
                include_str!("../fixtures/consummatio/algebra-kernels.flx"),
                0,
                "(ok 5, ok 5, ok 2)\n(ok array [2] [2 1], err singular)\n(array [2 2] [1 0 0 1], ok array [2 2] [2 0 0 3])\nok ok array [2] [2 3]\n(5, cx(2, -3))\n(ok cx(14, 0), ok array [1 1] [cx(-3, 4)], ok array [1 1] [cx(1, -2)])\nerr badshape\n",
            ),
            (
                include_str!("../fixtures/consummatio/statistics.flx"),
                0,
                "(?1 5/2, ?1 5/2, ?0)\n(?1 5/4, ?1 -5/4)\n(?1 17/10, ?1 5/2)\n([1 3 6 10], [3 5 7], [?0 ?0 ?1 1 ?1 2])\n([(b, 2) (a, 2) (c, 1)], [b a])\n",
            ),
            (
                include_str!("../fixtures/consummatio/probability.flx"),
                0,
                "err badparams\nok (ok 0.5, ok [0.5 0.5], err range, [2], 1b, 1b, [b a])\n",
            ),
            (
                include_str!("../fixtures/consummatio/regression.flx"),
                0,
                "ok (2, [2])\nerr badparams\nok (2, 2)\nok {stat := 0; p := 1; df := 2}\nerr badshape\n",
            ),
            (
                include_str!("../fixtures/consummatio/numerical-solvers.flx"),
                0,
                "(ok 1, ok 1)\n(ok 1, ok 1)\n(err badbracket, err singular)\n(err badparams, err badparams)\n",
            ),
            (
                include_str!("../fixtures/consummatio/numerical-references.flx"),
                0,
                include_str!("../fixtures/consummatio/numerical-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/authored-dense.flx"),
                0,
                include_str!("../fixtures/consummatio/authored-dense.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/spectral-references.flx"),
                0,
                include_str!("../fixtures/consummatio/spectral-references.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/adaptive-sampling.flx"),
                0,
                "(ok -0.2, err budget)\nok ((3.5, 6.5), 1b, 1b)\nok err badparams\n",
            ),
            (
                include_str!("../fixtures/consummatio/household-values.flx"),
                0,
                "(STRASSE, écho, ?1 child, ?0)\n(a::b, 2)\n([é x], é, é)\n(ffi, ffi)\n(ok ?1 aa, ok ?0, err badpattern [)\n(ok 11016, ok 1969-12-31, err baddate 1900-02-29)\nday 1\n|   1.12|\n",
            ),
            (
                include_str!("../fixtures/consummatio/data-codecs.flx"),
                0,
                "ok {\"amount\":340282366920938463463374607431768211457,\"price\":12.50,\"tag\":null}\nerr invalidjson EOF while parsing an object at line 1 column 1\nok 1b\nerr rowerr 3\n",
            ),
            (
                include_str!("../fixtures/consummatio/numeric-reductions.flx"),
                0,
                "(?1 5/2, ?1 5/2, ?1 1, ?1 0, ?1 3/2)\n(?0, ?0, ?1 1)\n(array [2] [?1 3 ?1 8], array [2] [?1 1 ?1 5], array [2] [?0 ?0])\n(2.34, ok 2/3, err divzero)\n",
            ),
            (
                include_str!("../fixtures/consummatio/structural-values.flx"),
                0,
                "(b, [4 8], 0, [{label := a; score := 4} {label := b; score := 8}])\n([({label := a; score := 4}, {tag := x}) ({label := a; score := 4}, {tag := y}) ({label := b; score := 8}, {tag := x}) ({label := b; score := 8}, {tag := y})], 0)\n(#{3 : 9; 1 : 1; 2 : 4}, 3)\n(err missing, err again)\n",
            ),
            (
                include_str!("../fixtures/consummatio/composed-action-applicatives.flx"),
                0,
                "ok 5\nok 7\nok [11 12]\nerr stop\nok 5\nok 14\n?1 6\n?1 8\n?1 ?1 23\n?0\n?1 6\n?1 25\n",
            ),
            (
                include_str!("../fixtures/consummatio/action-applicatives.flx"),
                0,
                "ready\nfunction\n4\n5\n8\n8\n9\n2\n7\n9\n2\n7\n3\n1\n[3 1]\n7\n?1 7\nabsent\n?0\n6\nerr stop\n?1 [11 12]\n4\nok 5\n5\n6\nok [5 6]\narray [2] [5 6]\n11\n",
            ),
            (
                include_str!("../fixtures/consummatio/action-references.flx"),
                0,
                "ready\n4\n5\n9\n2\n7\n9\n2\n7\n[3 1]\ntyped\nok 8\n?1 7\n",
            ),
            (CLOSED, 42, ""),
            (
                include_str!("../fixtures/consummatio/grouped-summaries.flx"),
                0,
                include_str!("../fixtures/consummatio/grouped-summaries.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/eager-grouping.flx"),
                0,
                include_str!("../fixtures/consummatio/eager-grouping.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/table-windows.flx"),
                0,
                include_str!("../fixtures/consummatio/table-windows.stdout"),
            ),
            (SUSPENSION, 42, ""),
            (
                include_str!("../../benchmarks/workloads/composite/reconciliation.flx"),
                0,
                include_str!("../../benchmarks/workloads/composite/expected/reconciliation.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/startup-optionals.flx"),
                0,
                "(?0, ?1 7)\n",
            ),
            (
                include_str!("../fixtures/consummatio/startup-optional-closure.flx"),
                0,
                "begin\nforced\n9\nforced\n9\nend\n",
            ),
            (
                include_str!("../fixtures/consummatio/startup-composition.flx"),
                0,
                "(?0, ?1 7, (?0, ?1 7, 16))\n20\n20\n(21, 21)\n",
            ),
            (
                include_str!("../../benchmarks/qualification/transitus/closures.flx"),
                0,
                "[8 11 16]\n",
            ),
            (
                include_str!("../fixtures/consummatio/first-class-geometry.flx"),
                0,
                include_str!("../fixtures/consummatio/first-class-geometry.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/first-class-table-assembly.flx"),
                0,
                include_str!("../fixtures/consummatio/first-class-table-assembly.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/contextual-closure-root.flx"),
                0,
                "before\n2\n",
            ),
            (
                concat!(
                    include_str!("../fixtures/consummatio/contextual-closure-initializers.flx"),
                    "!^ =>\n    ! print \"before\"\n    ! print collection\n",
                ),
                0,
                "before\n2\n",
            ),
            (
                include_str!("../fixtures/consummatio/map-record-optional.flx"),
                0,
                "[?1 1 ?1 2]\n",
            ),
            (
                include_str!("../fixtures/consummatio/map-callable-forms.flx"),
                0,
                "[8 9]\n[-1 2]\n",
            ),
            (
                include_str!("../fixtures/consummatio/map-suspension.flx"),
                0,
                "begin\n1\n1\n2\n(2, 2, 3)\nend\n",
            ),
            (
                include_str!("../fixtures/consummatio/map-record-order.flx"),
                0,
                "[{second := 2; first := 1} {second := 4; first := 3}]\n[{second := 5; first := 5} {second := 6; first := 6}]\n[{second := 5; first := 5} {second := 6; first := 6}]\n",
            ),
            (
                include_str!("../fixtures/consummatio/sort-eager.flx"),
                0,
                "[3 6 4 1 2]\n",
            ),
            (
                include_str!("../fixtures/consummatio/table-transport.flx"),
                0,
                "[tagged 10 tagged 20]\n[1 2]\n1\n[({key := 1; task := <action>}, {value := tagged 10}) ({key := 2; task := <action>}, {value := tagged 20})]\n",
            ),
            (
                include_str!("../fixtures/consummatio/sequence-bind-values.flx"),
                0,
                "[{value := ?1 1} {value := ?1 1} {value := ?0} {value := ?0}]\n[11 -9 12 -8]\n[8 9]\n",
            ),
            (
                include_str!("../fixtures/consummatio/sequence-bind-actions.flx"),
                0,
                "begin\n1\n1\n2\n(2, 2, 3)\nend\n",
            ),
            (
                include_str!("../fixtures/consummatio/join-variants.flx"),
                0,
                include_str!("../fixtures/consummatio/join-variants.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/join-callable-forms.flx"),
                0,
                include_str!("../fixtures/consummatio/join-callable-forms.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/asof-joins.flx"),
                0,
                include_str!("../fixtures/consummatio/asof-joins.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/filter-callable-forms.flx"),
                0,
                include_str!("../fixtures/consummatio/filter-callable-forms.stdout"),
            ),
            (
                include_str!("../fixtures/consummatio/filter-record-table.flx"),
                0,
                include_str!("../fixtures/consummatio/filter-record-table.stdout"),
            ),
        ] {
            for backend in [ExecutionBackend::Default, ExecutionBackend::Vm] {
                let result = backend.during(|| {
                    run_source_with_options(
                        source,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                    )
                });
                let result = result.unwrap();
                assert_eq!(result.status, status);
                assert_eq!(result.stdout, stdout);
            }
        }
    }
}

#[test]
fn vm_only_qualification_rejects_reference_selections_and_legacy_preview() {
    for backend in [ExecutionBackend::Hir, ExecutionBackend::Preview] {
        let error = backend
            .during(|| run_source_with_options(CLOSED, RuntimeOptions::default()))
            .unwrap_err();
        assert!(error.message.contains("HIR and Preview are unavailable"));
    }
    let error = flux_lang::hir_eval::with_registrum(true, || {
        run_source_with_options(CLOSED, RuntimeOptions::default())
    })
    .unwrap_err();
    assert!(error.message.contains("HIR and Preview are unavailable"));
    // An explicit default still wins over the legacy toggle and selects VM.
    let output = ExecutionBackend::Default.during(|| {
        flux_lang::hir_eval::with_registrum(true, || {
            run_source_with_options(CLOSED, RuntimeOptions::default())
        })
    });
    assert_eq!(output.unwrap().status, 42);
}

#[test]
fn vm_only_qualification_cli_and_profiles_execute_without_hir_dispatch() {
    let directory = TempDir::with_script("vm-only-qualification", "closed.flx", CLOSED);
    for optimize in [false, true] {
        for mode in [None, Some("profile"), Some("phases")] {
            let mut command = flux();
            configure_execution(&mut command, !optimize, &[]);
            let output = command
                .current_dir(directory.path())
                .args(mode)
                .arg("closed.flx")
                .env("FLUX_EXECUTION_METRICS", "1")
                .output()
                .unwrap();
            assert_eq!(
                output.status.code(),
                Some(if mode == Some("phases") { 0 } else { 42 }),
                "{output:?}"
            );
            assert!(output.stdout.is_empty());
            if mode == Some("phases") {
                let stderr = String::from_utf8(output.stderr).unwrap();
                for field in [
                    "hir_dispatches",
                    "hir_fallback_dispatches",
                    "hir_root_action_entries",
                ] {
                    let expected = format!("{field}\t0");
                    assert!(stderr.lines().any(|line| line == expected), "{stderr}");
                }
            }
        }
    }
}

#[test]
fn vm_only_qualification_owns_imported_tree_traversal() {
    let directory = TempDir::with_script(
        "vm-only-tree-traversal",
        "main.flx",
        include_str!("../fixtures/consummatio/imported-tree-traversal.flx"),
    );
    directory.write(
        "tree.flx",
        include_str!("../../examples/modules/traversal/tree.flx"),
    );
    directory.write(
        "ordered.flx",
        include_str!("../../examples/modules/traversal/ordered.flx"),
    );
    for generic in [false, true] {
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let output = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "main.flx"])
            .output()
            .unwrap();
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{output:?}"
        );
        assert_eq!(output.stdout, b"(1b, 1b)\n(1b, 1b)\n1b\n");
    }
}

#[test]
fn vm_only_qualification_owns_imported_ordered_carriers() {
    use crate::support::ordered_traversal::{
        write_modules, ACTION_CALLS, NOMINAL_CALLS, STRICT_CALLS,
    };

    for case in [STRICT_CALLS, ACTION_CALLS, NOMINAL_CALLS] {
        let directory = TempDir::with_script("vm-only-ordered-carrier", "main.flx", case.source);
        write_modules(|file, source| {
            directory.write(file, source);
        });
        for generic in [false, true] {
            let mut command = flux();
            configure_execution(&mut command, generic, &[]);
            let output = command
                .current_dir(directory.path())
                .args(["--backend", "vm", "main.flx"])
                .output()
                .unwrap();
            assert!(
                output.status.success() && output.stderr.is_empty(),
                "{output:?}"
            );
            assert_eq!(output.stdout, case.stdout.as_bytes());
        }
    }
}

#[test]
fn vm_only_qualification_owns_imported_aggregation() {
    let repository = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let examples: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../../examples/manifest.json")).unwrap();
    for entry in [
        "examples/modules/abstractiones/aggregation-demo.flx",
        "examples/modules/abstractiones/grouping-demo.flx",
        "examples/modules/abstractiones/mergeable-demo.flx",
        "examples/modules/abstractiones/running-demo.flx",
        "examples/modules/algebra/monoid-demo.flx",
        "examples/modules/algebra/ring-demo.flx",
    ] {
        let expected = examples
            .iter()
            .find(|example| example["entry"] == entry)
            .and_then(|example| example["stdout"].as_str())
            .unwrap();
        for generic in [false, true] {
            let mut command = flux();
            configure_execution(&mut command, generic, &[]);
            let output = command
                .current_dir(repository)
                .args(["--backend", "vm", entry])
                .output()
                .unwrap();
            assert!(
                output.status.success() && output.stderr.is_empty(),
                "{entry}: {output:?}"
            );
            assert_eq!(output.stdout, expected.as_bytes(), "{entry}");
        }
    }
}

#[test]
fn vm_only_qualification_owns_nominal_file_actions() {
    const TEMPLATE: &str = include_str!("../fixtures/consummatio/nominal-file-actions.flx.in");
    for (format, error, exists, magic) in [
        ("csv", "csverr", "fileerr", None),
        ("arrow", "dataerr", "dataio", Some(&b"ARROW1"[..])),
        ("parquet", "dataerr", "dataio", Some(&b"PAR1"[..])),
    ] {
        let name = format!("observations.{format}");
        let source = TEMPLATE
            .replace("FILE_FORMAT", format)
            .replace("FILE_ERROR", error);
        for generic in [false, true] {
            let directory = TempDir::with_script("vm-only-nominal-file", "main.flx", &source);
            let mut command = flux();
            configure_execution(&mut command, generic, &[]);
            let output = command
                .current_dir(directory.path())
                .args(["--backend", "vm", "main.flx"])
                .output()
                .unwrap();
            assert!(
                output.status.success() && output.stderr.is_empty(),
                "{format}: {output:?}"
            );
            assert_eq!(
                output.stdout,
                format!("constructed\nok ()\nok (1b, 1b)\nerr {exists} exists {name}\n").as_bytes(),
                "{format}"
            );
            let bytes = std::fs::read(directory.path().join(&name)).unwrap();
            if let Some(magic) = magic {
                assert!(bytes.starts_with(magic) && bytes.ends_with(magic));
            } else {
                assert_eq!(
                    String::from_utf8(bytes).unwrap().replace("\r\n", "\n"),
                    "id,site,note\n1,fen,\n2,marsh,9\n"
                );
            }
            assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 2);
        }
    }
}

#[test]
fn vm_only_qualification_owns_dense_math_and_composition() {
    assert_owned_examples(&[
        "examples/basics/collections.flx",
        "examples/mathematics/array-calculus.flx",
        "examples/mathematics/axis-reduction.flx",
        "examples/mathematics/batched/demo.flx",
        "examples/mathematics/complex.flx",
        "examples/mathematics/dense-views.flx",
        "examples/mathematics/diagonal-geometry.flx",
        "examples/mathematics/linear-systems.flx",
        "examples/mathematics/matrix-products.flx",
        "examples/mathematics/multidimensional-math.flx",
        "examples/mathematics/numerical-plans.flx",
        "examples/mathematics/shape-frames.flx",
        "examples/mathematics/tensor.flx",
        "examples/tacit/modifiers.flx",
        "examples/tacit/windows.flx",
    ]);
}

#[test]
fn vm_only_qualification_owns_constrained_callable_values() {
    assert_owned_examples(&[
        "examples/mathematics/array-tacit-script.flx",
        "examples/modules/transformations/demo.flx",
        "examples/tacit/arithmetic.flx",
        "examples/tacit/callable.flx",
        "examples/tacit/forks.flx",
        "examples/tacit/universalia.flx",
    ]);
}

#[test]
fn vm_only_qualification_owns_nominal_data_transport() {
    assert_owned_examples(&[
        "examples/applications/astronomy/main.flx",
        "examples/library/results.flx",
        "examples/modules/effects/acquisition-demo.flx",
        "examples/statistics/probability-grids.flx",
        "examples/tables/deferred-observations.flx",
        "examples/tables/duplicates.flx",
        "examples/tables/open-rows.flx",
    ]);
}

#[test]
fn vm_only_qualification_owns_transformers_and_checked_batches() {
    assert_owned_examples(&[
        "examples/io/composed-actions.flx",
        "examples/modules/algebra/checked-batch-demo.flx",
        "examples/modules/effects/composition-demo.flx",
        "examples/modules/effects/nominal-environments.flx",
        "examples/modules/effects/nominal-transformers.flx",
        "examples/modules/effects/parser-demo.flx",
    ]);
}

fn assert_owned_examples(entries: &[&str]) {
    let repository = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let examples: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../../examples/manifest.json")).unwrap();
    for &entry in entries {
        let expected = examples
            .iter()
            .find(|example| example["entry"] == entry)
            .and_then(|example| example["stdout"].as_str())
            .unwrap();
        for generic in [false, true] {
            let mut command = flux();
            configure_execution(&mut command, generic, &[]);
            let output = command
                .current_dir(repository)
                .args(["--backend", "vm", entry])
                .output()
                .unwrap();
            assert!(
                output.status.success() && output.stderr.is_empty(),
                "{entry}: {output:?}"
            );
            assert_eq!(output.stdout, expected.as_bytes(), "{entry}");
        }
    }
}

#[test]
fn vm_only_qualification_retains_prefix_effects_before_the_late_extension_fault() {
    assert_vm_only_fault(
        "vm-only-residual-native-prefix",
        include_str!("../fixtures/consummatio/residual-native-prefix-fault.flx"),
        b"before\ncolumns\n<function>\nsource\n",
        "extension column length does not match table height",
    );
}

#[test]
fn vm_only_qualification_forces_native_table_operands_before_saturation_faults() {
    assert_vm_only_fault(
        "vm-only-forced-native-table",
        include_str!("../fixtures/consummatio/forced-native-table-fault.flx"),
        b"before\ncolumns\n<function>\ntable\n",
        "extension column length does not match table height",
    );
    assert_vm_only_fault(
        "vm-only-residual-slice-prefix",
        include_str!("../fixtures/consummatio/residual-slice-prefix-fault.flx"),
        b"before\nstart\nsize\n<function>\ntable\n",
        "slice start is one-based",
    );
}

#[test]
fn vm_only_qualification_retains_empty_column_and_query_fault_order() {
    assert_vm_only_fault(
        "vm-only-empty-column-result",
        include_str!("../fixtures/consummatio/empty-column-result-fault.flx"),
        b"before\ntable\nsaturate\n",
        "extension column length does not match table height",
    );
    assert_vm_only_fault(
        "vm-only-retained-query-filter",
        include_str!("../fixtures/consummatio/retained-query-filter-fault.flx"),
        b"before\n<function>\n[(note, s) (id, z)]\ndemand\n",
        "division by zero",
    );
}

#[test]
fn vm_only_qualification_preserves_selected_arm_faults() {
    assert_vm_only_fault(
        "vm-only-control-layout",
        include_str!("../fixtures/consummatio/control-layout-fault.flx"),
        b"before\n{label := second; id := 2}\nselected\n",
        "division by zero",
    );
}

#[test]
fn vm_only_qualification_preserves_selected_producer_faults_and_scope() {
    assert_vm_only_fault(
        "vm-only-selected-table-extent",
        include_str!("../fixtures/consummatio/selected-table-extent-fault.flx"),
        b"before\n([(note, s) (item, ?~t6) (mark, ?n)], [0 1 0], 1)\nselected\n",
        "record columns have unequal lengths",
    );
    assert_vm_only_fault(
        "vm-only-returned-extension-selected-fault",
        include_str!("../fixtures/consummatio/returned-extension-selected-fault.flx"),
        b"before\nsource\nselected\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-unowned-returned-extension-projection",
        include_str!("../fixtures/consummatio/unowned-returned-extension-projection.flx"),
        b"",
        "VM backend cannot own",
    );
}

#[test]
fn vm_only_qualification_preserves_symbolic_query_fault_order_and_ownership() {
    assert_vm_only_fault(
        "vm-only-symbolic-query-count",
        include_str!("../fixtures/consummatio/symbolic-query-count-fault.flx"),
        b"before\nseed\n([(note, s) (payload, ~t0)], 0)\nselected\n",
        "cannot unwrap ?0",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-source",
        include_str!("../fixtures/consummatio/symbolic-query-source-fault.flx"),
        b"before\ncount\nsource\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-reshape-fault",
        include_str!("../fixtures/consummatio/symbolic-query-reshape-fault.flx"),
        b"before\n[(tag, s) (value, ~t0)]\nselected\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-absent-query-reshape-fault",
        include_str!("../fixtures/consummatio/absent-query-reshape-fault.flx"),
        b"before\n[(value, ~t0) (tag, s)]\nselected\n",
        "record columns have unequal lengths",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-reshape-row-fault",
        include_str!("../fixtures/consummatio/symbolic-query-reshape-row-fault.flx"),
        b"before\n[(tag, s) (cell, ~t0)]\nselected\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-reshape-upstream-fault",
        include_str!("../fixtures/consummatio/symbolic-query-reshape-upstream-fault.flx"),
        b"before\n[(tag, s) (cell, ~t0)]\nselected\n",
        "cannot unwrap ?0",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-graph-select-fault",
        include_str!("../fixtures/consummatio/symbolic-query-graph-select-fault.flx"),
        b"before\ndemand\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-staged-live-symbolic-query-fault",
        include_str!("../fixtures/consummatio/staged-live-symbolic-query-fault.flx"),
        b"before\ndemand\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-passive-symbolic-table-package-fault",
        include_str!("../fixtures/consummatio/passive-symbolic-table-package-fault.flx"),
        b"before\nlater\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-passive-symbolic-table-extraction-fault",
        include_str!("../fixtures/consummatio/passive-symbolic-table-extraction-fault.flx"),
        b"before\nsibling\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-projected-symbolic-cell",
        include_str!("../fixtures/consummatio/unowned-projected-symbolic-cell.flx"),
        b"",
        "VM backend cannot own",
    );
    assert_vm_only_fault(
        "vm-only-read-only-symbolic-table-formal-fault",
        include_str!("../fixtures/consummatio/read-only-symbolic-table-formal-fault.flx"),
        b"before\nplanned\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-formal-cell",
        include_str!("../fixtures/consummatio/unowned-symbolic-formal-cell.flx"),
        b"",
        "VM backend cannot own",
    );
    assert_vm_only_fault(
        "vm-only-live-symbolic-query-reshape-input-fault",
        include_str!("../fixtures/consummatio/live-symbolic-query-reshape-input-fault.flx"),
        b"before\nselected\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-opaque-live-symbolic-reshape",
        include_str!("../fixtures/consummatio/unowned-opaque-live-symbolic-reshape.flx"),
        b"",
        "VM backend cannot own",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-closed-window-length",
        include_str!("../fixtures/consummatio/symbolic-query-closed-window-length-fault.flx"),
        b"before\n",
        "query window length differs from input row count",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-closed-window-empty",
        include_str!("../fixtures/consummatio/symbolic-query-closed-window-empty-fault.flx"),
        b"before\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-unowned-symbolic-query-window-column",
        include_str!("../fixtures/consummatio/unowned-symbolic-query-window-column.flx"),
        b"",
        "VM backend cannot own",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-live-window-fault",
        include_str!("../fixtures/consummatio/symbolic-query-live-window-fault.flx"),
        b"before\nplanned\n",
        "query window length differs from input row count",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-live-join-key-fault",
        include_str!("../fixtures/consummatio/symbolic-query-live-join-key-fault.flx"),
        b"before\nplanned\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-unowned-symbolic-query-join-key-payload",
        include_str!("../fixtures/consummatio/unowned-symbolic-query-join-key-payload.flx"),
        b"",
        "VM backend cannot own",
    );
    assert_vm_only_fault(
        "vm-only-first-class-symbolic-table-reader-fault",
        include_str!("../fixtures/consummatio/first-class-symbolic-table-reader-fault.flx"),
        b"before\nplanned\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-unowned-first-class-symbolic-table-escape",
        include_str!("../fixtures/consummatio/unowned-first-class-symbolic-table-escape.flx"),
        b"",
        "VM backend cannot own",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-live-sort-fault",
        include_str!("../fixtures/consummatio/symbolic-query-live-sort-fault.flx"),
        b"before\n0\nplanned\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-aggregate-key-fault",
        include_str!("../fixtures/consummatio/symbolic-query-aggregate-key-fault.flx"),
        b"before\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-aggregate-summary-fault",
        include_str!("../fixtures/consummatio/symbolic-query-aggregate-summary-fault.flx"),
        b"before\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-join-branch-fault",
        include_str!("../fixtures/consummatio/symbolic-query-join-branch-fault.flx"),
        b"before\n",
        "query window length differs from input row count",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-first-materialization-fault",
        include_str!("../fixtures/consummatio/symbolic-query-first-materialization-fault.flx"),
        b"before\nfirst-run\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-unowned-opaque-query-materialization",
        include_str!("../fixtures/consummatio/unowned-opaque-query-materialization.flx"),
        b"",
        "VM backend cannot own",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-ordinary-window-fault",
        include_str!("../fixtures/consummatio/symbolic-query-ordinary-window-fault.flx"),
        b"before\ndemand\n",
        "query window length differs from input row count",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-ordinary-startup-fault",
        include_str!("../fixtures/consummatio/symbolic-query-ordinary-startup-fault.flx"),
        b"",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-staged-limit-startup-fault",
        include_str!("../fixtures/consummatio/symbolic-query-staged-limit-startup-fault.flx"),
        b"",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-nominal-window-length-fault",
        include_str!("../fixtures/consummatio/symbolic-query-nominal-window-length-fault.flx"),
        b"before\ndemand\n",
        "query window length differs from input row count",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-table-reader-argument-fault",
        include_str!("../fixtures/consummatio/symbolic-table-reader-argument-fault.flx"),
        b"before\nargument\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-unowned-symbolic-table-reader-argument",
        include_str!("../fixtures/consummatio/unowned-symbolic-table-reader-argument.flx"),
        b"",
        "VM backend cannot own",
    );
    for (name, source) in [
        (
            "vm-only-symbolic-query-live-aggregate-key-fault",
            include_str!("../fixtures/consummatio/symbolic-query-live-aggregate-key-fault.flx"),
        ),
        (
            "vm-only-symbolic-query-live-aggregate-summary-fault",
            include_str!("../fixtures/consummatio/symbolic-query-live-aggregate-summary-fault.flx"),
        ),
    ] {
        assert_vm_only_fault(name, source, b"before\n0\nplanned\n", "division by zero");
    }
    assert_vm_only_fault(
        "vm-only-unowned-symbolic-query-curried-summary",
        include_str!("../fixtures/consummatio/unowned-symbolic-query-curried-summary.flx"),
        b"",
        "VM backend cannot own",
    );
    for (name, source) in [
        (
            "vm-only-symbolic-query-curried-key-fault",
            include_str!("../fixtures/consummatio/symbolic-query-curried-key-fault.flx"),
        ),
        (
            "vm-only-symbolic-query-curried-summary-fault",
            include_str!("../fixtures/consummatio/symbolic-query-curried-summary-fault.flx"),
        ),
    ] {
        assert_vm_only_fault(name, source, b"before\nplanned\n", "division by zero");
    }
    assert_vm_only_fault(
        "vm-only-first-class-query-symbolic-key-fault",
        include_str!("../fixtures/consummatio/first-class-query-symbolic-key-fault.flx"),
        b"before\nSort asc <- Source\ndemand\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-unowned-first-class-query-bundle-escape",
        include_str!("../fixtures/consummatio/unowned-first-class-query-bundle-escape.flx"),
        b"",
        "VM backend cannot own",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-returned-sort-prefix-key-fault",
        include_str!("../fixtures/consummatio/symbolic-query-returned-sort-prefix-key-fault.flx"),
        b"before\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-returned-sort-block-fault",
        include_str!("../fixtures/consummatio/symbolic-query-returned-sort-block-fault.flx"),
        b"before\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-returned-sort-mixed-key-fault",
        include_str!("../fixtures/consummatio/symbolic-query-returned-sort-mixed-key-fault.flx"),
        b"before\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-first-class-query-tuple-construction-fault",
        include_str!("../fixtures/consummatio/first-class-query-tuple-construction-fault.flx"),
        b"before\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-unowned-symbolic-query-returned-sort-prefix",
        include_str!("../fixtures/consummatio/unowned-symbolic-query-returned-sort-prefix.flx"),
        b"",
        "VM backend cannot own",
    );
    assert_vm_only_fault(
        "vm-only-unowned-symbolic-query-returned-sort-block-escape",
        include_str!(
            "../fixtures/consummatio/unowned-symbolic-query-returned-sort-block-escape.flx"
        ),
        b"",
        "VM backend cannot own",
    );
    assert_vm_only_fault(
        "vm-only-unowned-symbolic-query-returned-sort-mixed-escape",
        include_str!(
            "../fixtures/consummatio/unowned-symbolic-query-returned-sort-mixed-escape.flx"
        ),
        b"",
        "VM backend cannot own",
    );
    assert_vm_only_fault(
        "vm-only-first-class-query-tuple-summary-fault",
        include_str!("../fixtures/consummatio/first-class-query-tuple-summary-fault.flx"),
        b"before\nplanned\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-unowned-first-class-query-tuple-escape",
        include_str!("../fixtures/consummatio/unowned-first-class-query-tuple-escape.flx"),
        b"",
        "VM backend cannot own",
    );
    assert_vm_only_fault(
        "vm-only-unowned-symbolic-query-filter-projection-provider",
        include_str!(
            "../fixtures/consummatio/unowned-symbolic-query-filter-projection-provider.flx"
        ),
        b"",
        "VM backend cannot own",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-nominal-key-fault",
        include_str!("../fixtures/consummatio/symbolic-query-nominal-key-fault.flx"),
        b"before\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-unowned-symbolic-query-nominal-payload-reader",
        include_str!("../fixtures/consummatio/unowned-symbolic-query-nominal-payload-reader.flx"),
        b"",
        "VM backend cannot own",
    );
    assert_vm_only_fault(
        "vm-only-opaque-symbolic-reshape",
        include_str!("../fixtures/consummatio/unowned-opaque-symbolic-reshape.flx"),
        b"",
        "VM backend cannot own",
    );
}

#[test]
fn vm_only_qualification_preserves_run_formal_table_ownership() {
    assert_vm_only_fault(
        "vm-only-symbolic-query-named-re-source-fault",
        include_str!("../fixtures/consummatio/symbolic-query-named-re-source-fault.flx"),
        b"before\nplanned\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-symbolic-query-returned-sort-round-trip-callback-fault",
        include_str!(
            "../fixtures/consummatio/symbolic-query-returned-sort-round-trip-callback-fault.flx"
        ),
        b"before\nplanned\n",
        "division by zero",
    );
    for (name, source) in [
        (
            "vm-only-unowned-symbolic-query-local-run-provider",
            include_str!("../fixtures/consummatio/unowned-symbolic-query-local-run-provider.flx"),
        ),
        (
            "vm-only-unowned-symbolic-query-named-re-source-cycle",
            include_str!(
                "../fixtures/consummatio/unowned-symbolic-query-named-re-source-cycle.flx"
            ),
        ),
    ] {
        assert_vm_only_fault(name, source, b"", "VM backend cannot own");
    }
    assert_vm_only_fault(
        "vm-only-symbolic-query-run-formal-key-fault",
        include_str!("../fixtures/consummatio/symbolic-query-run-formal-key-fault.flx"),
        b"before\nplanned\n",
        "division by zero",
    );
    for (name, source) in [
        (
            "vm-only-unowned-symbolic-query-run-plan-suppliers",
            include_str!("../fixtures/consummatio/unowned-symbolic-query-run-plan-suppliers.flx"),
        ),
        (
            "vm-only-unowned-symbolic-query-run-formal-provider",
            include_str!("../fixtures/consummatio/unowned-symbolic-query-run-formal-provider.flx"),
        ),
        (
            "vm-only-unowned-symbolic-query-run-table-escape",
            include_str!("../fixtures/consummatio/unowned-symbolic-query-run-table-escape.flx"),
        ),
    ] {
        assert_vm_only_fault(name, source, b"", "VM backend cannot own");
    }
}

#[test]
fn vm_only_qualification_preserves_absent_table_fault_order() {
    assert_vm_only_fault(
        "vm-only-absent-table-cell",
        include_str!("../fixtures/consummatio/absent-table-cell-fault.flx"),
        b"before\nseed\n([(mark, ?n) (payload, ?~t2)], [1 2], [?1 7 ?0], 2)\nselected\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-absent-table-query",
        include_str!("../fixtures/consummatio/absent-table-query-fault.flx"),
        b"before\n([(id, z) (value, ?~t0)], 2)\ndemand\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-live-symbolic-query-profile",
        include_str!("../fixtures/consummatio/live-symbolic-query-profile-fault.flx"),
        b"before\n([(id, z) (value, ?~t0)], 3)\ndemand\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-live-symbolic-select-payload",
        include_str!("../fixtures/consummatio/unowned-live-symbolic-select-payload.flx"),
        b"",
        "VM backend cannot own",
    );
    assert_vm_only_fault(
        "vm-only-absent-table-operand",
        include_str!("../fixtures/consummatio/unowned-absent-table-operand.flx"),
        b"",
        "VM backend cannot own",
    );
}

#[test]
fn vm_only_qualification_preserves_empty_table_producer_argument_faults() {
    assert_vm_only_fault(
        "vm-only-empty-table-producer",
        include_str!("../fixtures/consummatio/empty-table-producer-fault.flx"),
        b"before\nseed\napply\n",
        "division by zero",
    );
}

#[test]
fn vm_only_qualification_retains_producer_operand_and_demand_order() {
    assert_vm_only_fault(
        "vm-only-empty-column-producer-argument",
        include_str!("../fixtures/consummatio/empty-column-producer-argument-fault.flx"),
        b"before\ntable\napply\n",
        "division by zero",
    );
    assert_vm_only_fault(
        "vm-only-empty-column-closure",
        include_str!("../fixtures/consummatio/empty-column-closure-fault.flx"),
        b"before\ntable\n<function>\napply\n",
        "extension column length does not match table height",
    );
    assert_vm_only_fault(
        "vm-only-retained-bound-filter",
        include_str!("../fixtures/consummatio/retained-bound-filter-fault.flx"),
        b"before\nprefix argument\n<function>\n[(note, s) (id, z)]\ndemand\n",
        "division by zero",
    );
}

#[test]
fn vm_only_qualification_keeps_symbolic_reader_application_boundaries() {
    for (name, source) in [
        (
            "vm-only-symbolic-table-reader-tuple-fault",
            include_str!("../fixtures/consummatio/symbolic-table-reader-tuple-argument-fault.flx"),
        ),
        (
            "vm-only-symbolic-table-reader-prefix-fault",
            include_str!("../fixtures/consummatio/symbolic-table-reader-prefix-argument-fault.flx"),
        ),
    ] {
        assert_vm_only_fault(name, source, b"before\nleft\nright\n", "division by zero");
    }
    for (name, source) in [
        (
            "vm-only-unowned-retained-symbolic-table-reader-prefix",
            include_str!(
                "../fixtures/consummatio/unowned-retained-symbolic-table-reader-prefix.flx"
            ),
        ),
        (
            "vm-only-unowned-symbolic-table-reader-bundle",
            include_str!("../fixtures/consummatio/unowned-symbolic-table-reader-bundle.flx"),
        ),
        (
            "vm-only-unowned-symbolic-table-reader-closure-result",
            include_str!(
                "../fixtures/consummatio/unowned-symbolic-table-reader-closure-result.flx"
            ),
        ),
    ] {
        assert_vm_only_fault(name, source, b"", "VM backend cannot own");
    }
}

#[test]
fn vm_only_qualification_retains_optional_operand_effects_before_missing_value() {
    assert_vm_only_fault(
        "vm-only-residual-optional",
        include_str!("../fixtures/consummatio/residual-optional-fault.flx"),
        b"before\noperand\nunwrap\n",
        "cannot unwrap ?0",
    );
}

fn assert_vm_only_fault(name: &str, source: &str, expected: &[u8], message: &str) {
    let directory = TempDir::with_script(name, "fault.flx", source);
    for generic in [false, true] {
        let mut command = flux();
        configure_execution(&mut command, generic, &[]);
        let output = command
            .current_dir(directory.path())
            .args(["--backend", "vm", "fault.flx"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(output.stdout, expected);
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(message), "{stderr}");
    }
}

#[test]
fn vm_only_qualification_missing_owner_fails_before_authored_effects() {
    let directory = TempDir::with_script("vm-only-unowned", "unowned.flx", UNOWNED);
    for backend in [None, Some("vm"), Some("hir")] {
        let mut command = flux();
        if let Some(backend) = backend {
            command.args(["--backend", backend]);
        }
        let output = command
            .current_dir(directory.path())
            .arg("unowned.flx")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty(), "{output:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.contains(if backend == Some("hir") {
                "HIR and Preview are unavailable"
            } else {
                "VM backend cannot own this program entry"
            }),
            "{stderr}"
        );
    }
}

#[test]
fn vm_only_qualification_native_host_actions_retain_nullary_values_and_force_fresh_input() {
    const RETAINED: &str = r#"<< io
read(u:()):!(?s^ioerr) := io.readln
pending := read ()
!^ =>
    ! print "constructed"
    first := ^? ! pending
    second := ^? ! pending
    last := ^? ! pending
    ! print (first, second, last)
"#;
    for (source, input, expected, forces, constructors) in [
        (
            RETAINED,
            "alpha\r\nbeta\n",
            "constructed\n(?1 alpha, ?1 beta, ?0)\n",
            5,
            3,
        ),
        (
            include_str!("../../benchmarks/qualification/transitus/ordered.flx"),
            "alpha\r\nbeta\n",
            "(alpha, ?1 beta)\n(empty, exact, false prefix, two true, other)\n",
            4,
            4,
        ),
    ] {
        let syntax = flux_lang::parser::parse(source).unwrap();
        let prepared =
            flux_lang::semantic::prepare(&syntax, flux_lang::semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            for backend in [ExecutionBackend::Default, ExecutionBackend::Vm] {
                let mut stdin = std::io::Cursor::new(input.as_bytes());
                let mut stdout = Vec::new();
                let (result, metrics, _) = backend
                    .during(|| {
                        prepared.run_with_host_execution_metrics(
                            &mut flux_lang::FsInput,
                            &mut stdin,
                            &[],
                            &mut stdout,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            false,
                        )
                    })
                    .unwrap();
                assert_eq!(result.status, 0);
                assert_eq!(stdout, expected.as_bytes());
                assert_eq!(metrics.hir_dispatches, 0);
                assert_eq!(metrics.hir_fallback_dispatches, 0);
                assert_eq!(metrics.hir_root_action_entries, 0);
                assert_eq!(metrics.vm_unsupported_routes, 0);
                assert_eq!(metrics.vm_host_leaf_entered, forces);
                assert_eq!(metrics.vm_host_leaf_returned, forces);
                assert_eq!(metrics.vm_native_host_constructor_calls, constructors);
            }
        }
    }
}

#[test]
fn vm_only_qualification_explain_keeps_query_demand_cold() {
    let source = include_str!("../fixtures/consummatio/symbolic-query-explain-cold.flx");
    let expected = include_str!("../fixtures/consummatio/symbolic-query-explain-cold.stdout");
    let syntax = flux_lang::parser::parse(source).unwrap();
    let prepared =
        flux_lang::semantic::prepare(&syntax, flux_lang::semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        for backend in [ExecutionBackend::Default, ExecutionBackend::Vm] {
            let mut stdout = Vec::new();
            let (result, metrics, _) = backend
                .during(|| {
                    prepared.run_with_host_execution_metrics(
                        &mut flux_lang::FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut stdout,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                        false,
                    )
                })
                .unwrap();
            assert_eq!(result.status, 0);
            assert_eq!(stdout, expected.as_bytes());
            assert_eq!(metrics.vm_owned_query_materialize, 0);
            assert_eq!(metrics.vm_query_callback_entries, 0);
            assert_eq!(metrics.vm_query_publications, 0);
            assert_eq!(metrics.hir_dispatches, 0);
            assert_eq!(metrics.hir_fallback_dispatches, 0);
        }
    }
}
