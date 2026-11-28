//! Effect traces are the observable oracle. Neither construction nor generic
//! context operations implicitly force, unwrap, propagate or memoize.
use super::specialised_arrays::{equivalent, Outcome};
use flux_lang::{
    hir_eval, parser,
    semantic::{prepare, Mode, Policy},
    OpenedInput, RuntimeInput, RuntimeOptions,
};
use std::io;

#[test]
fn delayed_ap_bind_and_replay_evaluate_in_specified_order() {
    equivalent(
        r#"
<< "act"
inc(x:z):z := + x 1z
af:!(z->z) := ! =>
    saved := ! print "function"
    &inc
ax:!z := ! =>
    saved := ! print "argument"
    7z
report(x:z):!z := ! =>
    saved := ! print x
    * x 2z
bad(x:z):z := // x 0z
unused := @: &bad ax
app:!(z->z)->!z->!z := &act.ap
pipeline := act.bind &report (@@ app (af, ax))
!^ =>
    ! print "start"
    a := ! pipeline
    b := ! pipeline
    ! print (a,b)
"#,
        Outcome::Ok("start\nfunction\nargument\n8\nfunction\nargument\n8\n(16, 16)\n"),
        &[],
    )
}

#[test]
fn source_and_result_actions_are_distinct_and_errors_remain_data() {
    equivalent(
        r#"
<< "act"
bad:z^s := ^0 "missing"
ok(x:z^s):b := ^+ x
later(x:z):!(()^ioerr) := print x
empty:[z] := []
empty_actions:[!z] := []
ap_map:(z->!(()^ioerr))->!z->!(!(()^ioerr)) := &@:
!^ =>
    kept := ! act.collect [act.pure bad act.pure bad]
    success := ! (@: &ok (act.pure bad))
    nested := ! (@@ ap_map (&later, act.pure 12z))
    ! print (kept,success)
    ! nested
    a := ! act.traverse &later empty
    b := ! act.collect empty_actions
    ! print (a,b)
"#,
        Outcome::Ok("([err missing err missing], 0b)\n12\n([], [])\n"),
        &[],
    )
}

#[test]
fn traversal_performs_first_action_before_fatal_second_callback() {
    equivalent(
        r#"
<< "act"
emit(x:z):!(()^ioerr) := print (// 6z x)
p := act.traverse &emit [2z 0z 3z]
!^ =>
    ! print "before"
    ignored := ! p
    ! print "unreachable"
"#,
        Outcome::Fault {
            stdout: "before\n3\n",
            diagnostic: &["division by zero", "R0001"],
        },
        &[],
    )
}

struct Input(Vec<String>);
impl RuntimeInput for Input {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        self.0.push(path.to_owned());
        if path == "missing" {
            return Err(io::Error::new(io::ErrorKind::NotFound, "fixture missing"));
        }
        Ok(OpenedInput {
            reader: Box::new(io::Cursor::new(path.as_bytes().to_vec())),
            byte_len: None,
        })
    }
}

const READS: &str = r#"
<< "act"
<< "io"
unused := act.map &^+ (io.read "never")
read/1 : s -> !(s^ioerr) => io.read
reads := act.traverse &read ["left" "missing" "right"]
!^ =>
    a := ! reads
    b := ! reads
    ! print (@: &^+ a, @: &^+ b)
"#;

#[test]
fn host_reads_are_delayed_and_each_replayed_including_after_a_typed_error() {
    let parsed = parser::parse(READS).unwrap();
    let program = prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
    for optimize in [false, true] {
        let mut input = Input(Vec::new());
        let mut output = Vec::new();
        hir_eval::run_with_host_options(
            program.hir().unwrap(),
            &mut input,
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
            input.0,
            ["left", "missing", "right", "left", "missing", "right"]
        );
        assert_eq!(output, b"([1b 0b 1b], [1b 0b 1b])\n");
    }
}

#[test]
fn deep_plan_destruction_is_iterative_and_forcing_respects_depth() {
    let definitions = r#"
<< "act"
inc(x:z):z := + x 1z
step(a:!z,x:n):!z := act.map &inc a
p := /: &step (act.pure 0z) (.. 1n 1000n)
"#;
    equivalent(
        &format!("{definitions}\n!^ =>\n    ! print \"unforced\"\n"),
        Outcome::Ok("unforced\n"),
        &[],
    );
    equivalent(
        &format!("{definitions}\n!^ =>\n    x := ! p\n    ! print x\n"),
        Outcome::Fault {
            stdout: "",
            diagnostic: &["depth limit", "R0001"],
        },
        &[("FLUX_MAX_DEPTH", "32")],
    );
}

#[test]
fn insufficient_live_plan_storage_denies_before_any_host_effect() {
    equivalent(
        READS,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["memory limit", "R0001"],
        },
        &[("FLUX_MAX_MEMORY", "1")],
    );
}

#[test]
fn traversal_reserves_its_known_output_before_the_first_host_call() {
    let declarations = r#"
<< "act"
<< "io"
read(x:n):!(s^ioerr) := io.read "should-not-open"
work := act.traverse &read [CELLS]
"#
    .replace("CELLS", &vec!["1n"; 256].join(" "));
    // Determine just enough space to construct (but not force) exactly this
    // plan. This keeps the check independent of pointer width, allocation
    // metadata and whether the input sequence was already instrumented.
    let parse = |tail: &str| parser::parse(&format!("{declarations}\n! =>\n    {tail}\n")).unwrap();
    let inert = parse("()");
    let force = parse("x := ! work\n    ()");
    let inert = prepare(&inert, Mode::Script, Policy::TypedOnly).unwrap();
    let force = prepare(&force, Mode::Script, Policy::TypedOnly).unwrap();
    for optimize in [false, true] {
        let mut host = Input(Vec::new());
        let mut run = |hir: &_, memory| {
            let mut options = RuntimeOptions {
                optimize,
                ..Default::default()
            };
            options.resources.max_memory = memory;
            hir_eval::run_with_host_options(
                hir,
                &mut host,
                &mut io::empty(),
                &[],
                &mut io::sink(),
                options,
            )
        };
        let (mut lo, mut hi) = (1, 1 << 20);
        assert!(run(inert.hir().unwrap(), hi).is_ok());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if run(inert.hir().unwrap(), mid).is_err() {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let failed = run(force.hir().unwrap(), hi).expect_err("admission must fail before reading");
        assert!(
            failed.message.contains("memory limit"),
            "{}",
            failed.message
        );
        assert!(host.0.is_empty());
    }
}

#[test]
fn host_cancellation_during_traversal_keeps_first_read_and_stops_before_second() {
    use flux_lang::CancellationToken;
    struct CancellingInput {
        token: CancellationToken,
        paths: Vec<String>,
    }
    impl RuntimeInput for CancellingInput {
        fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
            self.paths.push(path.to_owned());
            self.token.cancel();
            Ok(OpenedInput {
                reader: Box::new(io::empty()),
                byte_len: Some(0),
            })
        }
    }
    let parsed = parser::parse(READS).unwrap();
    let program = prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
    for optimize in [true, false] {
        let token = CancellationToken::new();
        let mut host = CancellingInput {
            token: token.clone(),
            paths: Vec::new(),
        };
        let mut out = Vec::new();
        let err = hir_eval::run_with_host_cancellation(
            program.hir().unwrap(),
            &mut host,
            &mut io::empty(),
            &[],
            &mut out,
            RuntimeOptions {
                optimize,
                ..Default::default()
            },
            &token,
        )
        .unwrap_err();
        assert_eq!(host.paths, ["left"]);
        assert!(out.is_empty());
        assert!(
            err.message.contains("execution cancelled"),
            "{}",
            err.message
        );
        let diagnostic = err.structured().unwrap();
        assert_eq!(
            diagnostic.category,
            flux_lang::diagnostic::Category::RuntimeDomain
        );
        assert_eq!(diagnostic.primary.start, READS.find("! reads").unwrap());
    }
}

#[test]
fn completing_scalar_actions_releases_callback_frames_but_closures_escape() {
    equivalent(
        r#"
<< "act"
worker(x:n):!n := act.pure x
a := act.traverse &worker (.. 1n 20000n)
!^ =>
    xs := ! a
    ! print (# xs)
"#,
        Outcome::Ok("20000\n"),
        &[("FLUX_MAX_MEMORY", "2000000")],
    );
    equivalent(
        r#"
<< "act"
worker(x:n):!(n->n) := act.pure (\ y -> + x y)
a := act.traverse &worker [10n 20n 30n]
!^ =>
    xs := ! a
    ! print (@: (\ f -> @ f 5n) xs)
"#,
        Outcome::Ok("[15 25 35]\n"),
        &[],
    );
}

#[test]
fn failed_traversal_releases_frames_of_discarded_successes_before_replay() {
    equivalent(
        r#"
<< "act"

visit(x:z): !((z -> z)^s) := ! =>
    carry(y:z): z := + x y
    ? (= x 7z) (^0 "stop") (^1 &carry)

plan := act.traverse_result &visit (.. 1z 7z)

!^ =>
    first := ! plan
    ! print (^+ first)
    second := ! plan
    ! print (^+ second)
    third := ! plan
    ! print (^+ third)
    fourth := ! plan
    ! print (^+ fourth)
"#,
        Outcome::Ok("0b\n0b\n0b\n0b\n"),
        &[("FLUX_MAX_FRAMES", "20")],
    );
}
