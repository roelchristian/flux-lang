//! Observable monad laws for finite, well-typed computations. These laws
//! neither hide eager construction/fatal faults nor promise identical costs.
use crate::support::{canonical_flux, configure_execution, TempDir};
use flux_lang::{
    diagnostic::Category,
    hir_eval,
    parser::{parse_with_syntax, SyntaxPolicy},
    semantic::{prepare, Mode, Policy},
    CancellationToken, OpenedInput, RuntimeInput, RuntimeOptions,
};
use std::{io, process::Output};

fn canonical_check(source: &str, mode: Option<&str>, generic: bool) -> Output {
    let fixture = TempDir::with_script("flux-monads", "laws.flx", source);
    let mut command = canonical_flux();
    command
        .current_dir(fixture.path())
        .args(mode)
        .arg("laws.flx");
    configure_execution(&mut command, generic, &[]);
    command.output().expect("run canonical Flux program")
}

fn in_both_policies(source: &str, expected_stdout: &str, fault: Option<&str>) {
    for mode in [None, Some("run-hir")] {
        for generic in [false, true] {
            let out = canonical_check(source, mode, generic);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.stdout, expected_stdout.as_bytes(), "{mode:?}: {stderr}");
            if let Some(fault) = fault {
                assert_eq!(out.status.code(), Some(1), "{mode:?}: {stderr}");
                assert!(stderr.contains(fault), "{mode:?}: {stderr}");
            } else {
                assert!(
                    out.status.success() && stderr.is_empty(),
                    "{mode:?}: {stderr}"
                );
            }
        }
    }
}

const PURE_LAWS: &str = r#"
op(x:z):?z := ?1 x
rp(x:z):z^s := ^1 x
sp(x:z):[z] := [x]
inc(x:z):z := + x 1z
of(x:z):?z := ? (> x 0z) (?1 (+ x 1z)) ?0
og(x:z):?z := ?1 (* x 2z)
rf(x:z):z^s := ? (> x 0z) (^1 (+ x 1z)) (^0 "nonpositive")
rg(x:z):z^s := ^1 (* x 2z)
sf(x:z):[z] := [x (+ x 10z)]
sg(x:z):[z] := [x (-: x)]
ofg(x:z):?z := @>> &og (of x)
rfg(x:z):z^s := @>> &rg (rf x)
sfg(x:z):[z] := @>> &sg (sf x)
oi(x:z):?z := op (inc x)
ri(x:z):z^s := rp (inc x)
si(x:z):[z] := sp (inc x)
absent:?z := ?0
failed:z^s := ^0 "original"
empty:[z] := []
!^ =>
    ! print (== (@>> &of (op 3z)) (of 3z), == (@>> &rf (rp 3z)) (rf 3z), == (@>> &sf (sp 3z)) (sf 3z))
    ! print (== (@>> &op absent) absent, == (@>> &rp failed) failed, == (@>> &sp empty) empty)
    ! print (== (@>> &op (op 3z)) (op 3z), == (@>> &rp (rp 3z)) (rp 3z), == (@>> &sp [3z 8z]) [3z 8z])
    ! print (== (@>> &og (@>> &of (op 3z))) (@>> &ofg (op 3z)), == (@>> &og (@>> &of (op -3z))) (@>> &ofg (op -3z)))
    ! print (== (@>> &rg (@>> &rf (rp 3z))) (@>> &rfg (rp 3z)), == (@>> &rg (@>> &rf (rp -3z))) (@>> &rfg (rp -3z)))
    ! print (== (@>> &sg (@>> &sf [3z 8z])) (@>> &sfg [3z 8z]), @>> &sfg [3z 8z])
    ! print (== (@: &inc (op 3z)) (@>> &oi (op 3z)), == (@: &inc absent) (@>> &oi absent))
    ! print (== (@: &inc (rp 3z)) (@>> &ri (rp 3z)), == (@: &inc failed) (@>> &ri failed))
    ! print (== (@: &inc [3z 8z]) (@>> &si [3z 8z]), == (@: &inc empty) (@>> &si empty))
"#;

#[test]
fn optional_result_and_sequence_laws_preserve_absence_failure_and_order() {
    in_both_policies(
        PURE_LAWS,
        concat!(
            "(1b, 1b, 1b)\n(1b, 1b, 1b)\n(1b, 1b, 1b)\n",
            "(1b, 1b)\n(1b, 1b)\n(1b, [3 -3 13 -13 8 -8 18 -18])\n",
            "(1b, 1b)\n(1b, 1b)\n(1b, 1b)\n"
        ),
        None,
    );
}

#[test]
fn action_laws_compare_forced_values_and_effect_traces_not_plan_identity() {
    in_both_policies(
        r#"
<< "act"
m:!z := ! =>
    said := ! print "source"
    3z
f(x:z):!z := ! =>
    said := ! print "f"
    + x 1z
g(x:z):!z := ! =>
    said := ! print "g"
    * x 2z
fg(x:z):!z := @>> &g (f x)
inc(x:z):z := + x 1z
lift(x:z):!z := act.pure (inc x)
leftid := @>> &f (act.pure 3z)
leftassoc := @>> &g (@>> &f m)
rightassoc := @>> &fg m
!^ =>
    ! print "constructed"
    ! print (! leftid)
    ! print (! f 3z)
    ! print (! (@>> &act.pure m))
    ! print (! m)
    ! print (! leftassoc)
    ! print (! rightassoc)
    ! print (! (@: &inc m))
    ! print (! (@>> &lift m))
"#,
        concat!(
            "constructed\nf\n4\nf\n4\nsource\n3\nsource\n3\n",
            "source\nf\ng\n8\nsource\nf\ng\n8\nsource\n4\nsource\n4\n"
        ),
        None,
    );
}

const CHAIN: &str = r#"
<< "act"
seed:!(z^s) := !^ =>
    said := ! print "seed"
    3z
missing:!(z^s) := !^ =>
    said := ! print "missing"
    ^: "stop"
next(x:z):!(z^s) := !^ =>
    said := ! print x
    + x 1z
fail(x:z):!(z^s) := !^ =>
    said := ! print x
    ^: "callback stop"
watch(x:z^s):!b := act.pure (^+ x)
bind:(z->!(z^s))->!(z^s)->!(z^s) := &act.bind_result
combine := @ bind &next
chain := @ combine seed
skipped := @ combine missing
callback_fail := act.bind_result &next (act.bind_result &fail seed)
outer := @>> &watch missing
!^ =>
    ! print "constructed"
    ! print (! chain)
    ! print (! chain)
    ! print (! skipped)
    ! print (! callback_fail)
    ! print (! outer)
"#;

#[test]
fn fallible_bind_defers_and_replays_and_keeps_the_first_error() {
    in_both_policies(
        CHAIN,
        concat!(
            "constructed\nseed\n3\nok 4\nseed\n3\nok 4\n",
            "missing\nerr stop\nseed\n3\nerr callback stop\nmissing\n0b\n"
        ),
        None,
    );
}

const TRAVERSE: &str = r#"
<< "act"
visit(x:z):!(z^s) := !^ =>
    said := ! print x
    ^? (? (> x 0z) (^1 (* x 2z)) (^0 "stop"))
traverse:(z->!(z^s))->[z]->!([z]^s) := &act.traverse_result
plan := @@ traverse (&visit, [3z 0z -1z])
empty:[z] := []
!^ =>
    ! print "constructed"
    ! print (! plan)
    ! print (! plan)
    ! print (! act.traverse_result &visit empty)
    ! print (! act.traverse_result &visit [1z 3z])
    ! print (! act.traverse &visit [3z 0z -1z])
"#;

#[test]
fn fallible_traversal_stops_in_order_while_ordinary_traversal_keeps_all_results() {
    in_both_policies(
        TRAVERSE,
        concat!(
            "constructed\n3\n0\nerr stop\n3\n0\nerr stop\n",
            "ok []\n1\n3\nok [2 6]\n3\n0\n-1\n[ok 6 err stop err stop]\n"
        ),
        None,
    );
}

#[test]
fn construction_keeps_strict_operands_but_does_not_invoke_callbacks() {
    in_both_policies(
        r#"
<< "act"
fatal(x:z):!(z^s) := act.pure (^1 (// 1z x))
choose(f:z->!(z^s), x:z):z->!(z^s) := f
seed:!(z^s) := !^ =>
    said := ! print "seed"
    0z
unused := act.bind_result &fatal seed
unused_traversal := act.traverse_result &fatal [0z]
!^ =>
    ! print "before"
    plan := act.bind_result (choose &fatal (// 1z 0z)) seed
    ! print "unreachable"
"#,
        "before\n",
        Some("division by zero"),
    );
    in_both_policies(
        r#"
<< "act"
emit(x:z):!(z^s) := !^ =>
    said := ! print x
    // 6z x
plan := act.traverse_result &emit [2z 0z 3z]
!^ =>
    ! print "before"
    ignored := ! plan
    ! print "unreachable"
"#,
        "before\n2\n0\n",
        Some("division by zero"),
    );
}

#[test]
fn error_type_must_agree_in_direct_and_first_class_composition() {
    let prelude = r#"
<< "act"
source:!(z^s) := act.pure (^0 "source")
identity(x:z):z := x
next(x:z):!(z^z) := act.pure (^1 x)
plain(x:z):!z := act.pure x
"#;
    for (body, diagnostic) in [
        (
            "bad:!(z^z) := act.map_result &identity source",
            "incompatible error type",
        ),
        (
            "bad:(z->z)->!(z^s)->!(z^z) := &act.map_result",
            "incompatible error type",
        ),
        (
            "bad := act.bind_result &next source",
            "incompatible error type",
        ),
        ("bad := act.traverse_result &plain [1z]", "cannot unify"),
        (
            "bad:(z->!(z^z))->!(z^s)->!(z^z) := &act.bind_result",
            "incompatible error type",
        ),
        (
            "bad:(z->!(z^z))->[z]->!([z]^s) := &act.traverse_result",
            "cannot unify",
        ),
    ] {
        let out = canonical_check(&format!("{prelude}{body}\n"), Some("check"), false);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{body}: {stderr}");
        assert!(out.stdout.is_empty(), "{body}: {stderr}");
        assert!(stderr.contains(diagnostic), "{body}: {stderr}");
    }
}

fn parse_canonical(source: &str) -> flux_lang::parser::Program {
    parse_with_syntax(source, SyntaxPolicy::Canonical).expect("parse canonical source")
}

const ORIGIN: &str = r#"
<< "act"
seed:!(z^s) := !^ =>
    ^: "original origin"
never(x:z):!(z^s) := !^ =>
    // x 0z
chain := act.bind_result &never seed
!^ =>
    ignored := ^? ! chain
    ()
"#;

const MAP_ORIGIN: &str = r#"
<< "act"
seed:!(z^s) := !^ =>
    ^: "original origin"
never(x:z):z := // x 0z
chain := act.map_result &never seed
!^ =>
    ignored := ^? ! chain
    ()
"#;

#[test]
fn fallible_map_and_bind_retain_original_raise_and_explicit_propagation_spans() {
    for source in [ORIGIN, MAP_ORIGIN] {
        let parsed = parse_canonical(source);
        let ready = prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
        for optimize in [false, true] {
            let error = hir_eval::run_with_options(
                ready.hir().unwrap(),
                RuntimeOptions {
                    optimize,
                    ..Default::default()
                },
            )
            .unwrap_err();
            let diagnostic = error.structured().unwrap();
            assert_eq!(diagnostic.category, Category::RuntimeOperational);
            assert_eq!(diagnostic.primary.start, source.find("^:").unwrap());
            assert!(diagnostic.message.contains("original origin"), "{error}");
            assert_eq!(diagnostic.related.len(), 1, "{error}");
            assert_eq!(diagnostic.related[0].span.start, source.find("^?").unwrap());
        }
    }
}

#[test]
fn fallible_map_replays_source_and_leaves_nested_results_and_actions_as_data() {
    in_both_policies(
        r#"
<< "act"
source:!(z^s) := ! =>
    said := ! print "source"
    ^1 7z
next(x:z):z := + x 1z
later(x:z):!z := ! =>
    said := ! print "nested"
    + x 10z
rejected(x:z):z^s := ^0 "payload"
mapper:(z->z)->!(z^s)->!(z^s) := &act.map_result
partial := @ mapper &next
mapped := @ partial source
inner_action := act.map_result &later source
inner_result := act.map_result &rejected source
!^ =>
    ! print "constructed"
    ! print (! mapped)
    ! print (! mapped)
    ! print (! inner_result)
    active := ^= ! inner_action =>
        _ : act.pure 0z
    ! print "still suspended"
    ! print (! active)
"#,
        "constructed\nsource\nok 8\nsource\nok 8\nsource\nok err payload\nsource\nstill suspended\nnested\n17\n",
        None,
    );
}

struct TraceInput {
    paths: Vec<String>,
    cancel: Option<CancellationToken>,
}

impl RuntimeInput for TraceInput {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        self.paths.push(path.to_owned());
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
        if path == "missing" {
            return Err(io::Error::new(io::ErrorKind::NotFound, "fixture missing"));
        }
        Ok(OpenedInput {
            reader: Box::new(io::Cursor::new(path.as_bytes().to_vec())),
            byte_len: Some(path.len() as u64),
        })
    }
}

#[test]
fn host_io_is_suspended_and_replayed_but_never_issued_after_the_first_error() {
    let source = r#"
<< "act"
<< "io"
unused := act.traverse_result &io.read ["unused"]
plan := act.traverse_result &io.read ["left" "missing" "right"]
!^ =>
    a := ! plan
    b := ! plan
    ! print (^+ a, ^+ b)
"#;
    let parsed = parse_canonical(source);
    let ready = prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
    for optimize in [false, true] {
        let mut host = TraceInput {
            paths: Vec::new(),
            cancel: None,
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
        assert_eq!(host.paths, ["left", "missing", "left", "missing"]);
        assert_eq!(output, b"(0b, 0b)\n");
    }
}

#[test]
fn host_cancellation_preserves_the_first_read_without_starting_a_later_one() {
    let source = r#"
<< "act"
<< "io"
plan := act.traverse_result &io.read ["left" "right"]
!^ =>
    ! print "before"
    ignored := ! plan
    ! print "unreachable"
"#;
    let parsed = parse_canonical(source);
    let ready = prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
    for optimize in [false, true] {
        let token = CancellationToken::new();
        let mut host = TraceInput {
            paths: Vec::new(),
            cancel: Some(token.clone()),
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
        assert_eq!(host.paths, ["left"]);
        assert_eq!(output, b"before\n");
        assert!(error.message.contains("execution cancelled"), "{error}");
    }
}

#[test]
fn traversal_retains_escaping_error_frames_and_nested_results_as_payloads() {
    in_both_policies(
        r#"
<< "act"
<< "res"
work(x:z):!(z^(z->z)) := !^ =>
    ^: (\ y -> + x y)
apply(f:z->z):z := @ f 10z
inner(x:z):z^s := ^0 "payload"
wrap(x:z):!((z^s)^s) := act.pure (^1 (inner x))
!^ =>
    failure := ! act.traverse_result &work [2z]
    ! print (res.maperr &apply failure)
    ! print (! act.traverse_result &wrap [2z 4z])
"#,
        "err 12\nok [err payload err payload]\n",
        None,
    );
}
