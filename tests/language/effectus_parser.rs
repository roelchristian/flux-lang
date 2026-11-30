use super::fixture::Fixture;
use flux_lang::{
    hir_eval,
    semantic::{prepare_modules, Mode, Policy},
    OpenedInput, RuntimeInput, RuntimeOptions,
};
use std::io;

struct NoInput;
impl RuntimeInput for NoInput {
    fn open(&mut self, _: &str) -> io::Result<OpenedInput> {
        panic!("pure parsing must never open a host reader");
    }
}

fn fixture(source: &str) -> Fixture {
    let case = Fixture::canonical(source);
    case.write(
        "parser-combinators.flx",
        include_str!("../../examples/modules/effects/parser-combinators.flx"),
    );
    case.write(
        "reader-t.flx",
        include_str!("../../examples/modules/effects/reader-t.flx"),
    );
    case.write(
        "state-t.flx",
        include_str!("../../examples/modules/effects/state-t.flx"),
    );
    case
}

fn run(source: &str, optimize: bool) -> Result<Vec<u8>, flux_lang::Error> {
    let case = fixture(source);
    let checked = flux_lang::check_path(&case.path().join("main.flx")).unwrap();
    let prepared = prepare_modules(
        &checked.program,
        Mode::Script,
        Policy::TypedOnly,
        &checked.module_inputs,
    )
    .unwrap();
    let mut out = Vec::new();
    hir_eval::run_with_host_options(
        prepared.hir().unwrap(),
        &mut NoInput,
        &mut io::empty(),
        &[],
        &mut out,
        RuntimeOptions {
            optimize,
            ..Default::default()
        },
    )?;
    Ok(out)
}

const DECLS: &str = r#"
<< "./parser-combinators.flx" : parse

ab(input: [c]): (s, n) ^ s := parse.read_pair 'a' 'b' input
ac(input: [c]): (s, n) ^ s := parse.read_pair 'a' 'c' input
fatal(input: [c]): (s, n) ^ s := ^1 ("unreachable", :n (// 1z 0z))
"#;

#[test]
fn parser_choice_restarts_the_cursor_and_skips_unused_fallback() {
    let source = format!("{DECLS}\nfirst := parse.choose &ab &fatal ['a' 'b']\nsecond := parse.choose &ab &ac ['a' 'c']\n!^ =>\n    ! print (first, second)\n    ! print (ab ['a' 'd'], parse.keep ['a' 'd'])\n    ! print (parse.keep ['a' 'b'], parse.keep ['d'])\n");
    for optimize in [false, true] {
        assert_eq!(
            run(&source, optimize).unwrap(),
            b"(ok (ab, 3), ok (ac, 3))\n(err expected b at 2, found d, (err expected b at 2, found d, 2))\n((ok ab, 3), (err expected a at 1, found d, 1))\n"
        );
    }
}

#[test]
fn parser_declarations_run_without_host_io_or_output() {
    let source = format!("{DECLS}\nparsed := parse.choose &ab &ac ['a' 'c']\nfailed := ab ['a']\n");
    for optimize in [false, true] {
        assert!(run(&source, optimize).unwrap().is_empty());
    }
}

#[test]
fn parser_choice_does_not_catch_fatal_diagnostics() {
    let source = format!("{DECLS}\nresult := parse.choose &fatal &ab ['a' 'b']\n");
    for optimize in [false, true] {
        let err = run(&source, optimize).unwrap_err();
        assert!(err.message.contains("division by zero"), "{err}");
    }
}

#[test]
fn parser_demo_uses_the_same_checked_contract_in_source_and_hir() {
    fixture(include_str!("../../examples/modules/effects/parser-demo.flx")).accepts(
        "",
        "(ok (ab, 3), ok (ac, 3))\n(err expected c at 2, found d, err expected b at 2, reached end)\n(err expected b at 2, found d, (err expected b at 2, found d, 2))\n",
    );
}
