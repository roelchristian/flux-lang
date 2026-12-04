//! Reference-first T.06 differential regressions. The opt-in path may still
//! use HIR for selection; ownership assertions belong to the lowering PR.
use flux_lang::{
    diagnostic::{Category, Related},
    hir::Span,
    hir_eval::with_registrum,
    parser,
    semantic::{prepare, Mode, Prepared},
    Error, FsInput, RuntimeOptions,
};
use std::io;

const PATTERN: &str = include_str!("../../tests/fixtures/effects/exceptions/pattern_tail.flx");
const REPLACED: &str = include_str!("../../tests/fixtures/effects/exceptions/replaced_raise.flx");
const FATAL: &str = include_str!("../../tests/fixtures/effects/exceptions/fatal_payload.flx");
const SUCCESS: &str = include_str!("../../tests/fixtures/effects/exceptions/success_restore.flx");

fn span(source: &str, fragment: &str) -> Span {
    let mut matches = source.match_indices(fragment);
    let (offset, _) = matches
        .next()
        .unwrap_or_else(|| panic!("missing fragment {fragment}"));
    assert!(matches.next().is_none(), "ambiguous fragment {fragment}");
    Span::new(offset, offset + fragment.len())
}

fn observe(
    program: &Prepared<'_>,
    vm: bool,
    options: RuntimeOptions,
) -> (Result<u8, Error>, Vec<u8>) {
    let mut output = Vec::new();
    let result = with_registrum(vm, || {
        program.run_with_host_options(&mut FsInput, &mut io::empty(), &[], &mut output, options)
    });
    (result.map(|run| run.status), output)
}

fn metrics(program: &Prepared<'_>, vm: bool, optimize: bool, expected: &[u8]) -> usize {
    let mut output = Vec::new();
    let (report, _, resources) = with_registrum(vm, || {
        program.run_with_host_execution_metrics(
            &mut FsInput,
            &mut io::empty(),
            &[],
            &mut output,
            RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            },
            true,
        )
    })
    .unwrap();
    assert_eq!(report.status, 0);
    assert_eq!(output, expected);
    resources.unwrap().work_units
}

fn assert_work_prefixes(
    source: &str,
    expected_output: &[u8],
    terminal: impl Fn(Result<u8, Error>),
) {
    let parsed = parser::parse(source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        let baseline = observe(&prepared, false, options);
        assert_eq!(baseline.1, expected_output);
        terminal(baseline.0.clone());
        assert_eq!(observe(&prepared, true, options), baseline);
        let mut reached_terminal = false;
        for max_work in 1..=128 {
            let mut limited = options;
            limited.resources.max_work = max_work;
            let reference = observe(&prepared, false, limited);
            assert_eq!(
                observe(&prepared, true, limited),
                reference,
                "optimize={optimize}, max_work={max_work}"
            );
            if reference == baseline {
                reached_terminal = true;
                break;
            }
            let error = reference.0.unwrap_err();
            let diagnostic = error.structured().unwrap();
            assert_eq!(diagnostic.category, Category::RuntimeDomain);
            assert_eq!(diagnostic.message, "prototype execution limit exhausted");
            assert!(diagnostic.related.is_empty());
            assert!(expected_output.starts_with(&reference.1));
        }
        assert!(
            reached_terminal,
            "work cap did not reach the expected terminal state"
        );
    }
}

#[test]
fn exceptio_control_rejected_pattern_binding_does_not_charge_its_suffix() {
    let wildcard = PATTERN.replace("[ignored | unused]", "[ignored | _]");
    let parsed_bound = parser::parse(PATTERN).unwrap();
    let parsed_wildcard = parser::parse(&wildcard).unwrap();
    let bound = prepare(&parsed_bound, Mode::Script).unwrap();
    let wildcard = prepare(&parsed_wildcard, Mode::Script).unwrap();
    for optimize in [false, true] {
        let reference = metrics(&wildcard, false, optimize, b"8\n");
        for program in [&bound, &wildcard] {
            for vm in [false, true] {
                assert_eq!(metrics(program, vm, optimize, b"8\n"), reference);
            }
        }
    }
    assert_work_prefixes(PATTERN, b"8\n", |result| assert_eq!(result, Ok(0)));
}

#[test]
fn exceptio_control_recover_success_skips_the_entire_error_arm() {
    assert_work_prefixes(SUCCESS, b"42\n", |result| assert_eq!(result, Ok(0)));
}

#[test]
fn exceptio_control_new_raise_replaces_handled_origin_and_lexical_chain() {
    assert_work_prefixes(REPLACED, b"before\n", |result| {
        let error = result.unwrap_err();
        let diagnostic = error.structured().unwrap();
        assert_eq!(diagnostic.category, Category::RuntimeOperational);
        assert_eq!(
            diagnostic.primary,
            span(REPLACED, "^: replaced (+ amount 1z)")
        );
        assert!(diagnostic.message.ends_with("problem: replaced 7"));
        assert_eq!(
            diagnostic.related,
            [
                span(REPLACED, "^? rewrite input 0z"),
                span(REPLACED, "^? outbound 6z"),
            ]
            .map(|span| Related {
                span,
                label: "propagated here".into(),
            })
        );
    });
}

#[test]
fn exceptio_control_fatal_payload_never_raises_or_enters_typed_recovery() {
    assert_work_prefixes(FATAL, b"before\n", |result| {
        let error = result.unwrap_err();
        let diagnostic = error.structured().unwrap();
        assert_eq!(diagnostic.category, Category::RuntimeDomain);
        assert_eq!(diagnostic.primary, span(FATAL, "(// 9z divisor)"));
        assert_eq!(diagnostic.message, "division by zero");
        assert!(diagnostic.related.is_empty());
    });
}
