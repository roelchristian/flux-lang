//! Constructio preserves logical dense layout across the VM/native handoff.
use flux_lang::{
    hir_eval::with_registrum,
    parser,
    semantic::{prepare, Mode},
    FsInput, RuntimeOptions,
};
use std::io;

const DECLARATIONS: &str = r#"<< arr
rotate(order:[n], input:array[z]):array[z] := arr.axes order input
linear(order:[n], input:array[z]):[z] := arr.ravel (arr.axes order input)
window := arr.sect [2n 2n] [2n 3n] (form [4n 5n] (.. 1z 20z))
"#;

#[test]
fn dense_view_registers_preserve_logical_shape_and_materialisation_order() {
    let source = format!(
        "{DECLARATIONS}{}",
        r#"
empty:[z] := []
blank := form [0n 2n] empty
scalar := form [] [5z]
rotation := rotate [2n 1n] window
!^ =>
    ! print (dim rotation, ,. rotation)
    ! print (linear [2n 1n] window, linear [2n 1n] blank, linear [] scalar)
    ! print (dim (rotate [2n 1n] blank), dim (rotate [] scalar))
"#,
    );
    let parsed = parser::parse(&source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let mut work = None;
        for vm in [false, true] {
            let mut stdout = Vec::new();
            let (status, events, costs) = with_registrum(vm, || {
                prepared.run_with_host_execution_metrics(
                    &mut FsInput,
                    &mut io::empty(),
                    &[],
                    &mut stdout,
                    RuntimeOptions {
                        optimize,
                        ..RuntimeOptions::default()
                    },
                    true,
                )
            })
            .unwrap();
            assert_eq!(status.status, 0);
            // The source section is [7 8 9; 12 13 14] at a nonzero offset.
            assert_eq!(
                stdout,
                b"([3 2], [7 12 8 13 9 14])\n([7 12 8 13 9 14], [], [5])\n([2 0], [])\n"
            );
            assert_eq!(events.nucleus_array_calls, if vm { 9 } else { 0 });
            let measured = costs.unwrap().work_units;
            assert_eq!(*work.get_or_insert(measured), measured);
        }
    }
}

#[test]
fn invalid_dynamic_permutation_keeps_its_authored_error_before_materialisation() {
    let source = format!(
        "{DECLARATIONS}{}",
        r#"!^ =>
    ! print "before"
    ! print linear [1n 1n] window
    ! print "unreachable"
"#,
    );
    let parsed = parser::parse(&source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let errors = [false, true].map(|vm| {
            let mut stdout = Vec::new();
            let error = with_registrum(vm, || {
                prepared.run_with_host_options(
                    &mut FsInput,
                    &mut io::empty(),
                    &[],
                    &mut stdout,
                    RuntimeOptions {
                        optimize,
                        ..RuntimeOptions::default()
                    },
                )
            })
            .unwrap_err();
            assert_eq!(stdout, b"before\n");
            assert!(
                error
                    .message
                    .contains("complete one-based axis permutation"),
                "{error:?}"
            );
            let span = error.structured().unwrap().primary;
            assert_eq!(&source[span.start..span.end], "(arr.axes order input)");
            error
        });
        assert_eq!(errors[0], errors[1]);
    }
}

#[test]
fn nominal_element_layout_stays_on_hir_even_with_an_admitted_dense_route() {
    let source = format!(
        "{DECLARATIONS}{}",
        r#"stamp ::
    | ticket z
stamps(input:array[stamp]):[stamp] := arr.ravel input
unpack(input:stamp):z := ?= input =>
    ticket value : value
values := form [2n] [ticket 4z ticket 9z]
!^ =>
    ! print (@: unpack (stamps values))
    ! print linear [2n 1n] window
"#,
    );
    let parsed = parser::parse(&source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for vm in [false, true] {
        let mut stdout = Vec::new();
        let (status, events, _) = with_registrum(vm, || {
            prepared.run_with_host_execution_metrics(
                &mut FsInput,
                &mut io::empty(),
                &[],
                &mut stdout,
                RuntimeOptions::default(),
                false,
            )
        })
        .unwrap();
        assert_eq!(status.status, 0);
        assert_eq!(stdout, b"[4 9]\n[7 12 8 13 9 14]\n");
        // The two admitted operations are in linear, not the nominal ravel.
        assert_eq!(events.nucleus_array_calls, if vm { 2 } else { 0 });
    }
}
