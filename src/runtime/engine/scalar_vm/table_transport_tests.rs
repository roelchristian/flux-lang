//! Structured tables are ordinary VM values. Projection and row transport
//! neither invoke a selector nor grant authority to execute retained actions.
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    CancellationToken, ExecutionBackend, FsInput, RuntimeOptions,
};

const SOURCE: &str = include_str!("../../../../tests/fixtures/consummatio/table-transport.flx");
const OUTPUT: &[u8] = b"[tagged 10 tagged 20]\n[1 2]\n1\n[({key := 1; task := <action>}, {value := tagged 10}) ({key := 2; task := <action>}, {value := tagged 20})]\n";

#[test]
fn structured_tables_transport_nominals_and_suspensions_with_exact_work() {
    let syntax = parser::parse(SOURCE).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend, cutoff| {
            let mut output = Vec::new();
            let mut options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            options.resources.max_work = cutoff;
            let result = backend.during(|| {
                prepared.run_with_host_execution_metrics(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut output,
                    options,
                    true,
                )
            });
            match result {
                Ok((run, metrics, logical)) => {
                    assert_eq!(run.status, 0);
                    assert_eq!(output, OUTPUT);
                    if backend == ExecutionBackend::Vm {
                        assert!(metrics.scalar_vm_instructions > 0);
                        assert!(metrics.vm_native_value_transports > 0);
                        assert_eq!(metrics.hir_dispatches, 0);
                        assert_eq!(metrics.hir_fallback_dispatches, 0);
                        assert_eq!(metrics.hir_root_action_entries, 0);
                    }
                    (Ok((run.status, logical.unwrap().work_units)), output)
                }
                Err(error) => (Err(error), output),
            }
        };
        let expected = run(ExecutionBackend::Hir, 1_000_000);
        assert_eq!(run(ExecutionBackend::Vm, 1_000_000), expected);
        let mut reached = false;
        for cutoff in 1..1024 {
            let reference = run(ExecutionBackend::Hir, cutoff);
            assert_eq!(
                run(ExecutionBackend::Vm, cutoff),
                reference,
                "optimize={optimize}, work={cutoff}"
            );
            if reference == expected {
                reached = true;
                break;
            }
        }
        assert!(reached);
    }
}

#[test]
fn structured_table_transport_preserves_every_controlled_cancellation_poll() {
    compare_cancellation(SOURCE, OUTPUT);
}

#[test]
fn residual_table_round_trip_preserves_every_controlled_cancellation_poll() {
    let source = r#"<< df
source(rows:#.{x:z, | ~r}):#.{x:z, | ~r} := df.take 1n rows
copy(first:#.{x:z, | ~r}, live:#.{x:z, | ~r}):#.{x:z, | ~r} :=
    #: (:# (source live))
first := #[.{x := 1z, tag := "first"}]
live := #[.{tag := "second", x := 2z}]
saved := copy first live
!^ =>
    ! print "before"
    ! print (df.schema saved)
    ! print (copy first live)
"#;
    compare_cancellation(
        source,
        b"before\n[(tag, s) (x, z)]\n#[{tag := second; x := 2}]\n",
    );
}

#[test]
fn lexical_option_and_result_references_specialize_nested_table_layouts() {
    let source = r#"<< df
extract(input:?#(.{id:~a}, (n,s))):#(.{id:~a}, (n,s)) := @ &?! input
publish(rows:#(.{id:~a}, (n,s))):#(.{id:~a}, (n,s)) ^ s := @ &^1 rows
live := #[ (.{id := 1z}, (1n, "number")) ]
blank:#(.{id:s}, (n,s)) := #[]
!^ =>
    ! print "before"
    ! print (df.schema (extract (?1 live)))
    ! print (df.schema (extract (?1 blank)))
    ! print (publish live)
    ! print (publish blank)
"#;
    compare_cancellation(
        source,
        b"before\n[(1, .{id:z;}) (2, (n,s))]\n[(1, .{id:s;}) (2, (n,s))]\nok #[({id := 1}, (1, number))]\nok #[]\n",
    );
}

fn compare_cancellation(source: &str, output: &[u8]) {
    let syntax = parser::parse(source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend, cutoff| {
            let token = CancellationToken::new();
            let mut output = Vec::new();
            let mut execute = || {
                backend.during(|| {
                    prepared
                        .run_with_host_cancellation(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            &token,
                        )
                        .map(|run| run.status)
                })
            };
            let result = match cutoff {
                Some(cutoff) => during_poll_countdown(cutoff, execute),
                None => execute(),
            };
            (result, output)
        };
        let expected = run(ExecutionBackend::Hir, None);
        assert_eq!(expected, (Ok(0), output.to_vec()));
        assert_eq!(run(ExecutionBackend::Vm, None), expected);
        let mut reached = false;
        for cutoff in 0..2048 {
            let reference = run(ExecutionBackend::Hir, Some(cutoff));
            assert_eq!(
                run(ExecutionBackend::Vm, Some(cutoff)),
                reference,
                "optimize={optimize}, poll={cutoff}"
            );
            if reference == expected {
                reached = true;
                break;
            }
            assert_eq!(
                reference.0.unwrap_err().message,
                "R0001: execution cancelled"
            );
        }
        assert!(reached);
    }
}
