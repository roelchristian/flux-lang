//! Native dense geometry must preserve the checked view and work boundary.
use flux_lang::{
    hir_eval::with_registrum,
    parser,
    semantic::{prepare, Mode},
    FsInput, ResourcePolicy, RuntimeOptions,
};
use std::io;

const DECLARATION: &str = r#"<< arr
view(starts:[n], counts:[n], input:array[z]):array[z] := |: (arr.sect starts counts input)
"#;

#[test]
fn nucleus_dense_views_preserve_rank_offsets_and_work() {
    let source = format!(
        "{DECLARATION}{}",
        r#"
cube := form [2n 3n 4n] (.. 1z 24z)
cropped := view [1n 2n 3n] [2n 2n 2n] cube
list_turn(input:[[z]]):[[z]] := |: input
cells:[z] := []
empty := view [1n 1n] [1n 1n] (form [0n 2n] cells)
single := view [] [] (form [] [5z])
!^ =>
    ! print (dim cropped, arr.ravel cropped)
    ! print (dim empty, arr.ravel empty)
    ! print (dim single, arr.ravel single)
    ! print list_turn [[1z 2z] [3z 4z]]
"#,
    );
    let parsed = parser::parse(&source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm, max_work| {
            let mut stdout = Vec::new();
            let result = with_registrum(vm, || {
                prepared.run_with_host_execution_metrics(
                    &mut FsInput,
                    &mut io::empty(),
                    &[],
                    &mut stdout,
                    RuntimeOptions {
                        optimize,
                        resources: ResourcePolicy {
                            max_work,
                            ..ResourcePolicy::default()
                        },
                    },
                    true,
                )
            });
            (result, stdout)
        };
        let mut baseline = None;
        for vm in [false, true] {
            let (result, stdout) = run(vm, ResourcePolicy::default().max_work);
            let (status, events, costs) = result.unwrap();
            assert_eq!(status.status, 0);
            assert_eq!(
                stdout,
                b"([2 2 2], [7 19 11 23 8 20 12 24])\n([1 0], [])\n([], [5])\n[[1 3] [2 4]]\n"
            );
            assert_eq!(events.nucleus_array_calls, if vm { 6 } else { 0 });
            let work = costs.unwrap().work_units;
            assert_eq!(*baseline.get_or_insert(work), work);
        }
        let budget = baseline.unwrap() - 1;
        let observations = [false, true].map(|vm| {
            let (result, prefix) = run(vm, budget);
            let failure = result.unwrap_err();
            assert!(failure.message.contains("execution limit exhausted"));
            (prefix, failure)
        });
        assert_eq!(observations[0], observations[1]);
    }
}

#[test]
fn nucleus_dense_section_keeps_the_first_dynamic_fault() {
    for (counts, expected) in [
        ("[1n]", "starts and counts must match the array rank"),
        ("[1n 1n]", "starts must be one-based"),
    ] {
        let source = format!(
            r#"{DECLARATION}
input := form [1n 1n] [7z]
!^ =>
    ! print "before"
    ! print view [0n 1n] {counts} input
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
                assert!(error.message.contains(expected), "{error:?}");
                let span = error.structured().unwrap().primary;
                assert_eq!(
                    &source[span.start..span.end],
                    "(arr.sect starts counts input)"
                );
                error
            });
            assert_eq!(errors[0], errors[1]);
        }
    }
}
