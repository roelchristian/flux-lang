use crate::{
    diagnostic::Category,
    hir_eval::{cancellation::during_poll_countdown, with_registrum},
    parser,
    semantic::{prepare, Mode, Prepared},
    CancellationToken, Error, FsInput, RuntimeOptions,
};
use std::io;

const SOURCE: &str = include_str!("../../../../tests/fixtures/streams/seeded/staged.flx");
const MARKER: &[u8] = b"before\n";

#[derive(Clone, Copy)]
struct Operator {
    name: &'static str,
    syntax: &'static str,
    published: &'static [u8],
}

const SCAN: Operator = Operator {
    name: "scan",
    syntax: "\\:",
    published: b"before\n[7 71 713 7132]\nafter\n",
};
const FOLD: Operator = Operator {
    name: "fold",
    syntax: "/:",
    published: b"before\n7132\nafter\n",
};

fn for_operator(operator: Operator) -> String {
    SOURCE.replace("\\:", operator.syntax)
}

fn run(
    prepared: &Prepared<'_>,
    vm: bool,
    options: RuntimeOptions,
    poll_cutoff: Option<usize>,
) -> (Result<u8, Error>, Vec<u8>) {
    let mut output = Vec::new();
    let result = with_registrum(vm, || match poll_cutoff {
        Some(cutoff) => {
            let token = CancellationToken::new();
            let result = during_poll_countdown(cutoff, || {
                prepared.run_with_host_cancellation(
                    &mut FsInput,
                    &mut io::empty(),
                    &[],
                    &mut output,
                    options,
                    &token,
                )
            });
            assert_eq!(token.is_cancelled(), result.is_err());
            result
        }
        None => prepared.run_with_host_options(
            &mut FsInput,
            &mut io::empty(),
            &[],
            &mut output,
            options,
        ),
    });
    (result.map(|result| result.status), output)
}

#[test]
fn stages_and_operands_keep_first_failure_after_completed_elements() {
    const ITEMS: &str = "[(// 1z gate) 3z 2z]";
    for operator in [FOLD, SCAN] {
        let source = for_operator(operator);
        let malformed = [
            (
                source.replace(
                    "(callback 1z) (seed 1z) (items 1z)",
                    "(callback 0z) (seed 0z) (items 0z)",
                ),
                "// 10z gate",
            ),
            (
                source.replace("(seed 1z) (items 1z)", "(seed 0z) (items 0z)"),
                "// 7z gate",
            ),
            (source.replace("(items 1z)", "(items 0z)"), "(// 1z gate)"),
            (source.replace(ITEMS, "[(// 1z gate) 2z 3z]"), "(// 7z 0z)"),
            (
                source.replace(ITEMS, "[(// 1z gate) 3z 0z]"),
                "(// 9z digit)",
            ),
        ];
        for (source, first_fault) in malformed {
            let parsed = parser::parse(&source).unwrap();
            let prepared = prepare(&parsed, Mode::Script).unwrap();
            for optimize in [false, true] {
                let options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                let terminal = run(&prepared, false, options, None);
                assert_eq!(terminal.1, MARKER);
                let error = terminal.0.as_ref().unwrap_err();
                assert_eq!(error.start, source.find(first_fault).unwrap());
                let diagnostic = error.structured().unwrap();
                assert_eq!(diagnostic.category, Category::RuntimeDomain);
                assert_eq!(diagnostic.message, "division by zero");
                assert!(diagnostic.related.is_empty());
                assert_eq!(run(&prepared, true, options, None), terminal);
                let mut reached_terminal = false;
                for max_work in 1..=256 {
                    let mut limited = options;
                    limited.resources.max_work = max_work;
                    let reference = run(&prepared, false, limited, None);
                    assert_eq!(
                        run(&prepared, true, limited, None),
                        reference,
                        "{} {first_fault}, optimize={optimize}, work={max_work}",
                        operator.name
                    );
                    if reference == terminal {
                        reached_terminal = true;
                        break;
                    }
                    assert!(MARKER.starts_with(&reference.1));
                    assert_eq!(
                        reference.0.unwrap_err().message,
                        "R0001: prototype execution limit exhausted"
                    );
                }
                assert!(reached_terminal, "must visit the terminal fault");
            }
        }
    }
}

#[test]
fn every_poll_preserves_the_two_stages_and_single_external_publication() {
    const PREFIX: &str = "(= acc 712z) (// 7z 0z) (* acc 10z)";
    const ELEMENT: &str = "(= digit 0z) (// 9z digit) (+ carry digit)";
    for operator in [FOLD, SCAN] {
        let source = for_operator(operator);
        let parsed = parser::parse(&source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let prefix = source.find(PREFIX).unwrap();
        let element = source.find(ELEMENT).unwrap();
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let mut callback_order = Vec::new();
            let mut reached_publication = false;
            for cut in 0..=512 {
                let reference = run(&prepared, false, options, Some(cut));
                assert_eq!(
                    run(&prepared, true, options, Some(cut)),
                    reference,
                    "{}, optimize={optimize}, poll={cut}",
                    operator.name
                );
                let (outcome, output) = reference;
                assert!(operator.published.starts_with(&output));
                match outcome {
                    Ok(0) => {
                        assert_eq!(output, operator.published);
                        reached_publication = true;
                        break;
                    }
                    Ok(status) => panic!("unexpected exit {status}"),
                    Err(error) => {
                        assert_eq!(error.message, "R0001: execution cancelled");
                        let stage = if (prefix..prefix + PREFIX.len()).contains(&error.start) {
                            Some("prefix")
                        } else if (element..element + ELEMENT.len()).contains(&error.start) {
                            Some("element")
                        } else {
                            None
                        };
                        if let Some(stage) = stage {
                            assert_eq!(output, MARKER);
                            if callback_order.last() != Some(&stage) {
                                callback_order.push(stage);
                            }
                        }
                    }
                }
            }
            assert!(reached_publication);
            assert_eq!(
                callback_order,
                ["prefix", "element", "prefix", "element", "prefix", "element"],
                "cancellation must reach both authored stages of all three elements"
            );
        }
    }
}
