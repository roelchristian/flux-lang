//! Observational baseline for the T.10 native callback and demand protocol.
//! Equal results in Registrum mode do not imply that a callback was VM-owned.
use flux_lang::{
    diagnostic::Category,
    hir_eval::with_registrum,
    parser,
    semantic::{prepare, Mode, Prepared},
    CancellationToken, Error, FsInput, RuntimeOptions,
};
use std::io::{self, Write};

#[derive(Debug, Eq, PartialEq)]
struct Run {
    output: Vec<u8>,
    status: Result<u8, Error>,
    work: Option<usize>,
}

fn with_program(source: &str, check: impl FnOnce(&Prepared<'_>)) {
    let syntax = parser::parse(source).unwrap();
    check(&prepare(&syntax, Mode::Script).unwrap());
}

fn measure(checked: &Prepared<'_>, vm: bool, options: RuntimeOptions) -> Run {
    with_registrum(vm, || {
        let mut output = Vec::new();
        let mut work = None;
        let status = checked
            .run_with_host_execution_metrics(
                &mut FsInput,
                &mut io::empty(),
                &[],
                &mut output,
                options,
                true,
            )
            .map(|(result, _, resources)| {
                work = Some(resources.unwrap().work_units);
                result.status
            });
        Run {
            output,
            status,
            work,
        }
    })
}

fn verify_matrix(checked: &Prepared<'_>, max_work: usize) -> Run {
    let reference = measure(
        checked,
        false,
        RuntimeOptions {
            optimize: false,
            resources: flux_lang::ResourcePolicy {
                max_work,
                ..Default::default()
            },
        },
    );
    for (vm, optimize) in [(false, true), (true, false), (true, true)] {
        let options = RuntimeOptions {
            optimize,
            resources: flux_lang::ResourcePolicy {
                max_work,
                ..Default::default()
            },
        };
        assert_eq!(
            measure(checked, vm, options),
            reference,
            "vm={vm}; optimize={optimize}; max_work={max_work}"
        );
    }
    reference
}

fn assert_fault(source: &str, run: Run, prior_output: &[u8], site: &str) {
    assert_eq!(run.output, prior_output);
    let fault = run.status.unwrap_err();
    let diagnostic = fault.structured().unwrap();
    assert_eq!(diagnostic.category, Category::RuntimeDomain, "{fault:?}");
    assert_eq!(
        diagnostic.primary.start,
        source.find(site).unwrap(),
        "{fault:?}"
    );
    assert!(fault.message.contains("division by zero"), "{fault:?}");
}

#[test]
fn interleaving_resumes_the_correct_reader_and_repeated_demand_is_fresh() {
    let source = r#"
<< "stream"

left_value(x:n):n := // 60n x
right_value(x:n):n := // 77n x
left_input := stream.map &left_value (stream.from [2n 3n 0n])
right_input := stream.map &right_value (stream.from [7n 0n])
mixed := stream.interleave left_input right_input

!^ =>
    ! print (stream.collect (stream.take 0n (stream.window 3n mixed)))
    ! print (stream.collect (stream.take 3n mixed))
    ! print (stream.collect (stream.take 1n (stream.window 3n mixed)))
    ! print (stream.collect (stream.take 4n mixed))
"#;
    with_program(source, |checked| {
        assert_fault(
            source,
            verify_matrix(checked, RuntimeOptions::default().resources.max_work),
            b"[]\n[30 11 20]\n[[30 11 20]]\n",
            "// 77n x",
        );
    });
}

#[test]
fn dependent_generator_drains_the_current_child_before_staging_the_next_outer_value() {
    let source = r#"
<< "stream"

choose(outer:n):stream[n] := ? (= outer 1n) (stream.range 4n 2n) (stream.repeat (// 90n 0n))
plan := stream[(x, y) ; x: stream.range 1n 2n, y: choose x]

!^ =>
    ! print (stream.collect (stream.take 0n plan))
    ! print (stream.collect (stream.take 2n plan))
    ! print (stream.collect (stream.take 2n plan))
    ! print (stream.collect (stream.take 3n plan))
"#;
    with_program(source, |checked| {
        assert_fault(
            source,
            verify_matrix(checked, RuntimeOptions::default().resources.max_work),
            b"[]\n[(1, 4) (1, 5)]\n[(1, 4) (1, 5)]\n",
            "(// 90n 0n)",
        );
        for max_work in 1..=124 {
            verify_matrix(checked, max_work);
        }
    });
}

#[test]
fn optional_stop_suppresses_a_later_callback_but_not_an_earlier_fatal() {
    let source = r#"
visit(x:n):?n := ? (= x 9n) ?0 (?1 (// 16n x))

!^ =>
    ! print (@>/ visit [8n 4n])
    ! print (@>/ visit [2n 9n 0n])
    ! print (@>/ visit [2n 0n 9n])
"#;
    with_program(source, |checked| {
        assert_fault(
            source,
            verify_matrix(checked, RuntimeOptions::default().resources.max_work),
            b"?1 [2 4]\n?0\n",
            "(// 16n x)",
        );
    });
}

#[test]
fn complete_project_stage_still_precedes_filter_and_zero_query_limit() {
    let source = r#"
<< "query"

raw :: { count:n }
data:#raw := #[raw {count:=2n} raw {count:=0n}]
project(x:raw):.{sample:n} := .{sample:=// 60n .count x}
decide(x:.{sample:n}):b := = (// 88n 0n) .sample x
saved := query.limit 0n (query.filter &decide (query.select &project (query.from data)))

!^ =>
    ! print "constructed"
    ! print (query.run saved)
"#;
    with_program(source, |checked| {
        assert_fault(
            source,
            verify_matrix(checked, RuntimeOptions::default().resources.max_work),
            b"constructed\n",
            "// 60n .count",
        );
        // Check specific diagnostic identity as logical fuel becomes available,
        // not only whether all routes fault. The first order-changing cutoff
        // would otherwise be missed if both callback bodies divide by zero.
        for max_work in 1..=80 {
            verify_matrix(checked, max_work);
        }
    });
}

const ACTIONS: &str = r#"
one_action(x:n):!n := ! =>
    shown := ! print x
    + x 10n
plan := @>/ one_action [1n 2n 3n]

!^ =>
    ! print "constructed"
    ! print (! plan)
    ! print (! plan)
"#;

#[test]
fn action_traversal_restarts_with_ordered_effects_on_each_force() {
    with_program(ACTIONS, |checked| {
        let run = verify_matrix(checked, RuntimeOptions::default().resources.max_work);
        assert_eq!(run.status, Ok(0));
        assert!(run.work.unwrap() > 0);
        assert_eq!(
            run.output,
            b"constructed\n1\n2\n3\n[11 12 13]\n1\n2\n3\n[11 12 13]\n"
        );
    });
}

#[test]
fn cancelled_native_traversal_never_resumes_the_next_callback() {
    struct CancelAfterFirstLeaf {
        token: CancellationToken,
        events: Vec<u8>,
    }
    impl Write for CancelAfterFirstLeaf {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.events.extend_from_slice(bytes);
            if self.events.ends_with(b"\n1\n") {
                self.token.cancel();
            }
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    with_program(ACTIONS, |checked| {
        let run = |vm| {
            let token = CancellationToken::new();
            let mut sink = CancelAfterFirstLeaf {
                token: token.clone(),
                events: Vec::new(),
            };
            let error = with_registrum(vm, || {
                checked.run_with_host_cancellation(
                    &mut FsInput,
                    &mut io::empty(),
                    &[],
                    &mut sink,
                    RuntimeOptions::default(),
                    &token,
                )
            })
            .unwrap_err();
            (sink.events, error)
        };
        let (effects, error) = run(false);
        assert_eq!(
            (effects.as_slice(), error.message.as_str()),
            (b"constructed\n1\n".as_slice(), "R0001: execution cancelled")
        );
        assert_eq!(run(true), (effects, error));
    });
}
