use crate::support::{configure_execution, flux, script_output, TempDir};
use std::fmt::Write as _;

fn check_parity(source: &str, stdout: &str, limits: &[(&str, &str)], fault: Option<&str>) {
    let directory = TempDir::with_script("vm-lowering", "case.flx", source);
    let check = script_output(directory.path(), ["check"], "case.flx");
    assert!(check.status.success(), "{check:?}");
    for optimize in [false, true] {
        let label = format!("optimize={optimize}, limits={limits:?}");
        let mut vm = flux();
        configure_execution(&mut vm, !optimize, limits);
        #[cfg(feature = "backend-audit")]
        let audit = directory.join(format!("audit-{optimize}.jsonl"));
        #[cfg(feature = "backend-audit")]
        vm.env("FLUX_BACKEND_AUDIT", &audit)
            .env("FLUX_BACKEND_AUDIT_REFERENCE", "strict");
        #[cfg(not(feature = "vm-only-qualification"))]
        vm.args(["--backend", "vm"]);
        let vm = vm
            .current_dir(directory.path())
            .arg("case.flx")
            .output()
            .unwrap();
        let diagnostic = std::str::from_utf8(&vm.stderr).unwrap();
        assert_eq!(
            vm.stdout,
            stdout.as_bytes(),
            "{label}: {}",
            diagnostic.lines().next().unwrap_or_default()
        );
        if let Some(fault) = fault {
            assert_eq!(vm.status.code(), Some(1), "{label}: {diagnostic}");
            assert!(
                diagnostic
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .ends_with(fault),
                "{label}: {diagnostic}"
            );
        } else {
            assert_eq!(vm.status.code(), Some(0), "{label}: {diagnostic}");
            assert!(vm.stderr.is_empty(), "{label}: {diagnostic}");
        }

        #[cfg(not(feature = "vm-only-qualification"))]
        {
            let mut hir = flux();
            configure_execution(&mut hir, !optimize, limits);
            let hir = hir
                .current_dir(directory.path())
                .args(["--backend", "hir", "case.flx"])
                .output()
                .unwrap();
            assert_eq!(
                (vm.status, vm.stdout, vm.stderr),
                (hir.status, hir.stdout, hir.stderr),
                "{label}"
            );
        }

        #[cfg(feature = "backend-audit")]
        {
            let row: serde_json::Value =
                serde_json::from_slice(&std::fs::read(audit).unwrap()).unwrap();
            assert_eq!(row["backend"], "vm", "{label}: {row}");
            assert!(
                row["vm_instructions"].as_u64().unwrap() > 0,
                "{label}: {row}"
            );
            for counter in [
                "hir_eval_entries",
                "hir_fallback_entries",
                "hir_root_action_entries",
                "reference_eval_entries",
                "reference_reentries_refused",
                "unsupported_entries",
            ] {
                assert_eq!(row[counter], 0, "{label}: {counter}: {row}");
            }
        }
    }
}

#[test]
fn vm_only_qualification_lowering_deep_action_observes_runtime_depth() {
    for additions in [46, 47] {
        let expr = format!("{}1z", "+ 1z ".repeat(additions));
        let source =
            format!("!^ =>\n    ! print \"before\"\n    value := {expr}\n    ! print value\n");
        check_parity(&source, &format!("before\n{}\n", additions + 1), &[], None);
        check_parity(
            &source,
            "before\n",
            &[("FLUX_MAX_DEPTH", "30")],
            Some("R0001: prototype nesting or recursion limit (30) exceeded"),
        );
    }
}

#[test]
fn vm_only_qualification_lowering_large_eager_text_observes_runtime_memory() {
    let text = "x".repeat(2 * 1024 * 1024);
    for extra in ["", "y"] {
        let source = format!(
            "first := \"{text}\"\nsecond := \"{text}{extra}\"\n!^ =>\n    ! print \"after\"\n"
        );
        check_parity(&source, "after\n", &[], None);
        check_parity(
            &source,
            "",
            &[("FLUX_MAX_MEMORY", "3145728")],
            Some("case.flx:2:11: R0001: tracked runtime memory limit exceeded"),
        );
    }
}

#[test]
fn vm_only_qualification_lowering_large_eager_sequence() {
    // This initializer crosses the old source, instruction, register and
    // aggregate limits. Count its realized values through the action root.
    let source = format!(
        "values := [{}(+ 1n 2n)]\n!^ =>\n    ! print (# values)\n",
        "1n ".repeat(131_071),
    );
    check_parity(
        &source,
        "131072\n",
        &[("FLUX_MAX_ELEMENTS", "131072")],
        None,
    );
    check_parity(
        &source,
        "",
        &[("FLUX_MAX_ELEMENTS", "131071")],
        Some("case.flx:1:11: R0001: sequence exceeds the collection limit"),
    );
}

#[test]
fn vm_only_qualification_lowering_wide_block_and_pipeline_indexes() {
    let first_wide_index = usize::from(u16::MAX) + 1;
    let mut block = String::from("!^ =>\n");
    for slot in 0..first_wide_index {
        writeln!(block, "    slot{slot} := 7n").unwrap();
    }
    writeln!(
        block,
        "    add(value:n):n := + value 1n\n    answer := add slot{}\n    ! print answer",
        first_wide_index - 1,
    )
    .unwrap();
    check_parity(&block, "8\n", &[], None);

    let pipeline = format!(
        "value := |(7n{})\n!^ =>\n    ! print value\n",
        " ; $".repeat(first_wide_index)
    );
    check_parity(&pipeline, "7\n", &[], None);
}

#[test]
fn vm_only_qualification_lowering_wide_recovery_arm_index() {
    let first_wide_index = usize::from(u16::MAX) + 1;
    let mut source = String::from("issue ::\n");
    for tag in 0..=first_wide_index {
        writeln!(source, "    | e{tag}").unwrap();
    }
    source.push_str("failed:n^issue := ^0 e0\nselected := ^= failed =>\n");
    // The recovered constructor is in the last arm, beyond the old index limit.
    for tag in (0..=first_wide_index).rev() {
        writeln!(source, "    e{tag} : 7n").unwrap();
    }
    source.push_str("!^ =>\n    ! print selected\n");
    check_parity(&source, "7\n", &[], None);
}

#[test]
fn vm_only_qualification_lowering_computed_extension_columns() {
    let source = include_str!("../fixtures/consummatio/computed-extension-columns.flx");
    let opaque = source.replace("df.take 0n []", "df.take 0n (@ (\\values -> values) [])");
    let expected =
        "before\n(0, [(memo, s) (id, z) (column, ~t1)], [])\n[(memo, s) (id, z) (column, ~t1)]\n";
    check_parity(source, expected, &[], None);
    check_parity(&opaque, expected, &[], None);
    let live = opaque.replace("#[]", "#[.{memo := \"live\", id := 1z}]");
    check_parity(
        &live,
        "",
        &[],
        Some("R0001: extension column length does not match table height"),
    );
}

#[test]
fn vm_only_qualification_lowering_nested_residual_table_returns() {
    let declarations = include_str!("../fixtures/consummatio/nested-residual-table.flx");
    let root = format!("{declarations}!^ =>\n    ! print \"before\"\n    ! print (grow empty)\n");
    check_parity(&root, "before\n[#[]]\n", &[], None);

    let eager = format!("{declarations}retained := grow empty\n!^ =>\n    ! print retained\n");
    check_parity(&eager, "[#[]]\n", &[], None);

    let populated = eager.replace(
        "empty:#.{id:z} := #[]",
        "empty:#.{memo:s,id:z} := #[.{memo := \"keep\", id := 4z}]",
    );
    check_parity(
        &populated.replace(".{x := []}", ".{x := [7n]}"),
        "[#[{memo := keep; id := 4; x := 7}]]\n",
        &[],
        None,
    );
    check_parity(
        &populated,
        "",
        &[],
        Some("R0001: extension column length does not match table height"),
    );
}

#[test]
fn vm_only_qualification_lowering_wrapped_residual_table_witnesses() {
    let tuple = include_str!("../fixtures/consummatio/tuple-formal-table.flx");
    let root = format!("{tuple}!^ =>\n    ! print (grow empty)\n");
    check_parity(&root, "#[]\n", &[], None);
    let eager = format!("{tuple}retained := grow empty\n!^ =>\n    ! print retained\n");
    check_parity(&eager, "#[]\n", &[], None);

    let wrapped = include_str!("../fixtures/consummatio/wrapped-residual-table-extension.flx");
    check_parity(
        wrapped,
        concat!(
            "before\n#[{note := kept; id := 4; x := 7}]\n",
            "?1 #[{note := kept; id := 4; x := 8}]\n",
            "err #[{note := kept; id := 4; x := 9}]\n",
            "?1 #[{note := kept; id := 4; label := new}]\n",
        ),
        &[],
        None,
    );
    check_parity(
        &wrapped.replace(
            "packet:?#.{note:s,id:z} := ?1 rows",
            "packet:?#.{note:s,id:z} := ?0",
        ),
        "before\n",
        &[],
        Some("R0001: cannot unwrap ?0"),
    );
}

#[test]
fn vm_only_qualification_lowering_residual_tables_returned_by_callbacks() {
    let declarations = include_str!("../fixtures/consummatio/callback-table-source.flx");
    let producer = "empty:() -> #.{id:z} := \\unit -> #[]";
    for (startup, local, failure_output) in [
        ("", "    retained := grow empty\n", "before\n"),
        ("retained := grow empty\n", "", ""),
    ] {
        let source = format!(
            "{declarations}{startup}!^ =>\n    ! print \"before\"\n{local}    ! print retained\n    ! print (df.schema retained)\n"
        );
        check_parity(&source, "before\n#[]\n[(id, z) (x, n)]\n", &[], None);

        let populated = source.replace(
            producer,
            "empty:() -> #.{memo:s,id:z} := \\unit -> #[.{memo := \"keep\", id := 4z}]",
        );
        check_parity(
            &populated.replace(".{x := []}", ".{x := [7n]}"),
            "before\n#[{memo := keep; id := 4; x := 7}]\n[(memo, s) (id, z) (x, n)]\n",
            &[],
            None,
        );
        check_parity(
            &populated,
            failure_output,
            &[],
            Some("R0001: extension column length does not match table height"),
        );
        check_parity(
            &populated.replace("id := 4z", "id := // 1z 0z"),
            failure_output,
            &[],
            Some("R0001: division by zero"),
        );
    }
}

#[test]
fn vm_only_qualification_lowering_nominal_table_cartesian_product() {
    check_parity(
        include_str!("../fixtures/consummatio/nominal-table-cartesian.flx"),
        "([1], 0, [])\n",
        &[],
        None,
    );
}

#[test]
fn vm_only_qualification_lowering_shaped_local_contraction() {
    check_parity(
        include_str!("../fixtures/consummatio/shaped-local-contraction.flx"),
        "[3 2]\n",
        &[],
        None,
    );
}

#[test]
fn vm_only_qualification_lowering_generic_exact_division() {
    check_parity(
        include_str!("../fixtures/consummatio/generic-exact-division.flx"),
        "(16/21, [4/5 9/5], array [2] [4 7])\n(3/7, 2/9, 4/7)\n",
        &[],
        None,
    );
    let declarations = include_str!("../fixtures/consummatio/generic-dense-division.flx");
    let eager = format!("{declarations}retained := ratio ()\n!^ =>\n    ! print retained\n");
    check_parity(&eager, "array [2] [4 7]\n", &[], None);
}

#[test]
fn vm_only_qualification_lowering_stream_foldwith_call_forms() {
    check_parity(
        include_str!("../fixtures/consummatio/stream-foldwith-call-forms.flx"),
        "(4123, 4123)\n4123\n4123\n",
        &[],
        None,
    );
}

#[test]
fn vm_only_qualification_lowering_tensor_symbol_call_forms() {
    check_parity(
        include_str!("../fixtures/consummatio/tensor-symbol-call-forms.flx"),
        "([2 2], [4], [])\n([5 11 11 25], [5 11 11 25])\n(13, 13, [13], [4 6 6 9])\n([13], [13])\n",
        &[],
        None,
    );
}

#[test]
fn vm_only_qualification_lowering_signa_call_forms() {
    check_parity(
        include_str!("../fixtures/consummatio/signa-call-forms.flx"),
        "(5, 5, 5, 25, 7, 6)\n([3 7], [3 7], [8 12 12 16], [8 12 12 16])\n",
        &[],
        None,
    );
}

#[test]
fn vm_only_qualification_lowering_query_run_on_independent_plans() {
    let source = include_str!("../fixtures/consummatio/query-run-independent-suppliers.flx");
    check_parity(source, "before\n[2 1]\n[3 1]\nafter\n", &[], None);
    check_parity(
        &source.replace("make 3z", "make 0z"),
        "before\n[2 1]\n",
        &[],
        Some("case.flx:6:38: R0001: division by zero"),
    );
}
