//! Independent observable contracts for composed action application and collection.
use super::specialised_arrays::{equivalent_canonical, Outcome};
use flux_lang::{
    hir_eval,
    parser::{parse_with_syntax, SyntaxPolicy},
    semantic::{prepare, Mode, Policy},
    CancellationToken, OpenedInput, RuntimeInput, RuntimeOptions,
};
use std::io;

#[test]
fn typed_failure_and_absence_short_circuit_action_application_but_still_replay() {
    equivalent_canonical(
        r#"
<< "act" : effects

inc(x: z): z := + x 1z
bad_fn : !((z -> z)^s) := ! =>
    mark := ! print "result function"
    ^0 "function failed"
rarg : !(z^s) := ! =>
    mark := ! print "result argument should not run"
    ^1 10z
none_fn : !(?(z -> z)) := ! =>
    mark := ! print "optional function"
    ?0
some_fn : !(?(z -> z)) := ! =>
    mark := ! print "optional callable"
    ?1 &inc
oarg : !(?z) := ! =>
    mark := ! print "optional argument"
    ?1 10z

ap : !((z -> z)^s) -> !(z^s) -> !(z^s) := &effects.ap_result
partial := @ ap bad_fn
r := @ partial rarg
absent := effects.ap_optional none_fn oarg
present := effects.ap_optional some_fn oarg

!^ =>
    ! print "constructed"
    ! print (! r)
    ! print (! absent)
    ! print (! present)
    ! print (! absent)
"#,
        Outcome::Ok(concat!(
            "constructed\nresult function\nerr function failed\n",
            "optional function\n?0\noptional callable\noptional argument\n?1 11\noptional function\n?0\n",
        )),
        &[],
    );
}

#[test]
fn optional_application_preserves_an_action_returned_by_the_callback() {
    equivalent_canonical(
        r#"
<< "act"

later(x: z): !z := ! =>
    mark := ! print "deferred callback result"
    + x 1z
fn : !(?(z -> !z)) := act.pure (?1 &later)
arg : !(?z) := act.pure (?1 7z)
plan := act.ap_optional fn arg

!^ =>
    result := ! plan
    ! print "not forced"
    nested := ?! result
    ! print (! nested)
"#,
        Outcome::Ok("not forced\ndeferred callback result\n8\n"),
        &[],
    );
}

struct Host {
    paths: Vec<String>,
    cancel_at: Option<(&'static str, CancellationToken)>,
}
impl RuntimeInput for Host {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        self.paths.push(path.to_owned());
        if let Some((at, token)) = &self.cancel_at {
            if path == *at {
                token.cancel();
            }
        }
        if path == "missing" {
            return Err(io::Error::new(io::ErrorKind::NotFound, "test missing"));
        }
        Ok(OpenedInput {
            reader: Box::new(io::Cursor::new(path.as_bytes().to_vec())),
            byte_len: Some(path.len() as u64),
        })
    }
}

const COLLECT_DECLS: &str = r#"
<< "act"
<< "io"
<< "res"

lookup(path: s): !(?s) := ! =>
    got := ! io.read path
    res.optional got

result_plan := act.collect_result [io.read "left" io.read "missing" io.read "right"]
optional_plan := act.collect_optional [lookup "left" lookup "missing" lookup "right"]
"#;

#[test]
fn collecting_suspended_actions_replays_only_the_prefix_through_failure() {
    let source = format!(
        "{COLLECT_DECLS}\n!^ =>\n    r1 := ! result_plan\n    o1 := ! optional_plan\n    r2 := ! result_plan\n    o2 := ! optional_plan\n    ! print (^+ r1, ?+ o1, ^+ r2, ?+ o2)\n"
    );
    let parsed = parse_with_syntax(&source, SyntaxPolicy::Canonical).unwrap();
    let ready = prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
    for optimize in [false, true] {
        let mut host = Host {
            paths: Vec::new(),
            cancel_at: None,
        };
        let mut output = Vec::new();
        hir_eval::run_with_host_options(
            ready.hir().unwrap(),
            &mut host,
            &mut io::empty(),
            &[],
            &mut output,
            RuntimeOptions {
                optimize,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            host.paths,
            ["left", "missing", "left", "missing", "left", "missing", "left", "missing"]
        );
        assert_eq!(output, b"(0b, 0b, 0b, 0b)\n");
    }
}

#[test]
fn cancellation_during_composed_collection_cannot_be_converted_to_absence_or_typed_failure() {
    for plan in ["result_plan", "optional_plan"] {
        let source = format!(
            "{COLLECT_DECLS}\n!^ =>\n    ! print \"before\"\n    done := ! {plan}\n    ! print \"unreachable\"\n"
        );
        let parsed = parse_with_syntax(&source, SyntaxPolicy::Canonical).unwrap();
        let ready = prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
        for optimize in [false, true] {
            let token = CancellationToken::new();
            let mut host = Host {
                paths: Vec::new(),
                cancel_at: Some(("left", token.clone())),
            };
            let mut output = Vec::new();
            let error = hir_eval::run_with_host_cancellation(
                ready.hir().unwrap(),
                &mut host,
                &mut io::empty(),
                &[],
                &mut output,
                RuntimeOptions {
                    optimize,
                    ..Default::default()
                },
                &token,
            )
            .unwrap_err();
            assert_eq!(host.paths, ["left"], "{plan}");
            assert_eq!(output, b"before\n", "{plan}");
            assert_eq!(error.message, "R0001: execution cancelled");
        }
    }
}
