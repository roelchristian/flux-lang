//! Run admitted HIR through prepared and independent entry points and policies. A
//! process abort (e.g. host stack exhaustion) is not a resource diagnostic.
use crate::support::semantic::{equivalent, Outcome};

const LOOP_POLICY: &[(&str, &str)] = &[
    ("FLUX_MAX_DEPTH", "12"),
    ("FLUX_MAX_MEMORY", "8192"),
    ("FLUX_MAX_WORK", "3500000"),
];

const MUTUAL_TAIL: &str = r#"
run(limit:n):n :=
    left(n:n, v:n):n := ? =>
        = n 0n : v
        _ : @@ &right (- n 1n, + v 1n)
    right(n:n, v:n):n := ?= (= n 0n) =>
        1b : v
        0b : | =>
            - n 1n
            @ (@ &left $) (+ v 1n)
    left limit 0n
"#;

fn mutual_tail_law(n: usize) {
    equivalent(
        &format!("{MUTUAL_TAIL}!^ =>\n    ! print run {n}n\n"),
        Outcome::Ok(&format!("{n}\n")),
        LOOP_POLICY,
    );
}

#[test]
fn checked_tail_calls_reuse_scalar_activations_under_tight_limits() {
    mutual_tail_law(1_024);
}

#[test]
#[ignore = "scale qualification: Tier II and release validation"]
fn checked_tail_calls_reuse_scalar_activations_through_lexical_closures_and_tuple_apply() {
    mutual_tail_law(100_000);
}

#[test]
fn tail_results_keep_closures_and_actions_and_their_instance_evidence() {
    equivalent(
        r#"
select(n:n, x:z): () -> z := ? =>
    = n 0n : (\ unused -> x)
    _ : select (- n 1n) (+ x 1z)
send(n:n, x:z): !(()^ioerr) := ? =>
    = n 0n : !^ =>
        ! print x
    _ : send (- n 1n) (+ x 1z)
f := select 500n 2z
a := send 500n 3z
!^ =>
    ! print @ f ()
    ! a
"#,
        Outcome::Ok("502\n503\n"),
        LOOP_POLICY,
    );
}

#[test]
fn recovering_tail_arm_preserves_the_checked_payload() {
    equivalent(
        r#"
left(n:n):n := ? =>
    = n 0n : 777n
    _ : ^= (^0 (- n 1n)) =>
        x : left x
!^ =>
    ! print left 2000n
"#,
        Outcome::Ok("777\n"),
        LOOP_POLICY,
    );
}

#[test]
fn unchecked_recursive_value_growth_is_rejected_before_recursive_drop_or_render() {
    equivalent(
        r#"
chain ::
    | empty
    | link chain
grow(n:n, s:chain):chain := ? =>
    = n 0n : s
    _ : grow (- n 1n) (link s)
!^ =>
    ! print "entered"
    ! print grow 100000n empty
"#,
        Outcome::Fault {
            stdout: "entered\n",
            diagnostic: &["R0001", "recursively nested", "limit"],
        },
        LOOP_POLICY,
    );
}

#[test]
fn infinite_tail_cycle_exhausts_work_not_host_or_evaluation_depth() {
    equivalent(
        r#"
forever(n:n):n := forever n
!^ =>
    ! print "entered"
    ! print forever 42n
"#,
        Outcome::Fault {
            stdout: "entered\n",
            diagnostic: &["R0001", "execution limit exhausted"],
        },
        &[
            ("FLUX_MAX_DEPTH", "10"),
            ("FLUX_MAX_WORK", "700"),
            ("FLUX_MAX_MEMORY", "8192"),
        ],
    );
}

#[test]
fn a_captured_binding_can_reference_a_younger_frame_after_lexical_promotion() {
    equivalent(
        r#"
box(x) := \ u -> x
probe(n:n, x:~a):~a :=
    -- f's invocation frame is younger than the local block that stores f.
    f := box x
    seek(k:n) := ? =>
        = k 0n : @ f ()
        _ : seek (- k 1n)
    seek n
!^ =>
    ! print (.hot (probe 500n .{hot := 7z}), .cold (probe 500n .{cold := "ok"}))
"#,
        Outcome::Ok("(7, ok)\n"),
        LOOP_POLICY,
    );
}

#[test]
fn exact_failure_is_at_the_innermost_authored_operand_after_tail_transfer() {
    equivalent(
        r#"
pick(n:n):z := ? =>
    = n 0n : 19z
    _ : pick (- n 1n)
!^ =>
    ! print "before"
    ! print pick 3n
"#,
        Outcome::Fault {
            stdout: "before\n",
            diagnostic: &["R0001", "exact numeric resource bit limit", "= n 0n : 19z"],
        },
        &[("FLUX_MAX_EXACT_BITS", "4")],
    );
}

#[test]
fn scalar_loop_work_is_preserved_and_retained_frames_do_not_grow_with_iterations() {
    use flux_lang::{
        semantic::{prepare, Mode},
        FsInput, ResourcePolicy, RuntimeOptions,
    };
    fn run(n: usize, optimize: bool) -> flux_lang::EvaluationStats {
        let source = format!("loop(n:n,acc:n):n := ? =>\n    = n 0n : acc\n    _ : loop (- n 1n) (+ acc 1n)\n! =>\n    loop {n}n 0n\n");
        let program = flux_lang::parser::parse(&source).unwrap();
        let prepared = prepare(&program, Mode::Inspection).unwrap();
        let measured = prepared
            .view_timed_with_host_options(
                &mut FsInput,
                &mut std::io::empty(),
                &[],
                &mut Vec::new(),
                RuntimeOptions {
                    optimize,
                    resources: ResourcePolicy {
                        max_depth: 10,
                        max_memory: 8192,
                        ..ResourcePolicy::default()
                    },
                },
            )
            .unwrap();
        assert_eq!(measured.value, n.to_string());
        measured.stats
    }
    let small = run(10, true);
    // Each iteration debits one checked user application, its expressions
    // and native operations. Only the physical retention of frames changes.
    for optimize in [false, true] {
        let larger = run(500, optimize);
        assert_eq!(larger.work_used - small.work_used, (500 - 10) * 15);
        assert_eq!(larger.frames, small.frames);
        assert_eq!(larger.tracked_peak_bytes, small.tracked_peak_bytes);
    }
}

const FOLD: &str = r#"
advance(a:n, item:n):n :=
    next := + a 1n
    local(delta:n):n := + next delta
    local 0n
"#;

fn callback_frame_budget(n: usize) {
    // The input sequence must fit, but retaining even one activation per
    // callback would exceed this budget. Each callback makes a lexical
    // tail call that temporarily promotes the trampoline's protected mark.
    equivalent(
        &format!("{FOLD}\n!^ =>\n    ! print (/: &advance 0n (.. 1n {n}n))\n"),
        Outcome::Ok(&format!("{n}\n")),
        &[
            ("FLUX_MAX_ELEMENTS", &n.to_string()),
            ("FLUX_MAX_FRAMES", "16"),
            ("FLUX_MAX_MEMORY", "10000000"),
            ("FLUX_MAX_WORK", "5000000"),
        ],
    );
}

#[test]
fn synchronous_callbacks_release_promoted_frames_under_tight_limits() {
    callback_frame_budget(1_024);
}

#[test]
#[ignore = "scale qualification: Tier II and release validation"]
fn synchronous_callbacks_do_not_pin_locally_promoted_call_frames() {
    callback_frame_budget(120_000);
}

fn callback_profiles(n: usize) -> [flux_lang::EvaluationStats; 2] {
    use flux_lang::{
        parser::parse,
        semantic::{prepare, Mode},
        ExecutionBackend, FsInput, ResourcePolicy, RuntimeOptions,
    };

    let source = format!("{FOLD}\n! =>\n    /: &advance 0n (.. 1n {n}n)\n");
    let program = parse(&source).unwrap();
    let prepared = prepare(&program, Mode::Inspection).unwrap();
    [false, true].map(|optimize| {
        let measured = ExecutionBackend::Default
            .during(|| {
                prepared.view_timed_with_host_options(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut Vec::new(),
                    RuntimeOptions {
                        optimize,
                        resources: ResourcePolicy {
                            max_elements: n,
                            max_memory: n * 48 + 16 * 1024,
                            max_work: 5_000_000,
                            ..ResourcePolicy::default()
                        },
                    },
                )
            })
            .unwrap();
        assert_eq!(measured.value, n.to_string());
        measured.stats
    })
}

fn callback_resource_law(small: usize, large: usize) {
    let small_profiles = callback_profiles(small);
    let large_profiles = callback_profiles(large);
    for (a, b) in small_profiles.into_iter().zip(large_profiles) {
        assert_eq!(b.work_used - a.work_used, (large - small) * 15);
        assert_eq!(a.frames, b.frames);
        assert!(b.frames <= 3, "retained frames: {}", b.frames);
        let extra = b.tracked_peak_bytes.unwrap() - a.tracked_peak_bytes.unwrap();
        assert!(extra <= (large - small) * 48 + 16 * 1024, "{extra}");
    }
}

#[test]
fn synchronous_callback_resource_law_is_bounded_at_commit_scale() {
    callback_resource_law(100, 1_024);
}

#[test]
#[ignore = "scale qualification: Tier II and release validation"]
fn synchronous_callback_frames_stay_bounded_without_reducing_logical_work() {
    callback_resource_law(100, 120_000);
}

#[test]
fn a_lexical_raise_retains_its_captured_payload_until_recovery() {
    equivalent(
        r#"
failing(x:z):z^(() -> z) := ^ =>
    =>
        saved := + x 7z
        ^: (\unused -> saved)
!^ =>
    ! print ^= failing 12z =>
        f : @ f ()
"#,
        Outcome::Ok("19\n"),
        &[],
    );
}

#[test]
fn a_root_function_can_be_partially_applied_to_a_local_closure() {
    equivalent(
        r#"
drive(f:() -> z,y:z):z := + (@ f ()) y
make(x:z):z -> z :=
    saved := + x 1z
    @ &drive (\unused -> saved)
first := make 8z
second := make 10z
!^ =>
    ! print (@ first 2z, @ second 3z)
"#,
        Outcome::Ok("(11, 14)\n"),
        &[],
    );
}

#[test]
fn a_standard_embedding_thread_reports_non_tail_and_opaque_depth_exhaustion() {
    const CHILD: &str = "FLUX_TEST_NATIVE_BRIDGE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tail_execution::a_standard_embedding_thread_reports_non_tail_and_opaque_depth_exhaustion", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "child aborted: {}",
            String::from_utf8_lossy(&child.stderr)
        );
        return;
    }
    // A process abort cannot be mistaken for a Flux diagnostic.
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            for source in [
            "f(n:n):n := ? =>\n    = n 0n : 0n\n    _ : + 1n f (- n 1n)\n!^ =>\n    ! print f 100000n\n",
            "f(n:n):n := ? =>\n    = n 0n : 0n\n    _ : +/ (@: &f [(- n 1n)])\n!^ =>\n    ! print f 100000n\n",
            "go(n:n):!(()^ioerr) := !^ =>\n    ! go (+ n 1n)\n!^ =>\n    ! go 0n\n",
        ] {
            let why = flux_lang::run_source(source).unwrap_err().message;
            assert!(why.starts_with("R0001:") && why.contains("limit"), "{why}");
        }
        })
        .unwrap()
        .join()
        .unwrap();
}

fn linked_sum(iterations: usize, links_per_call: usize, end: &str) -> String {
    let successor = format!(
        "{}s{}",
        "link (".repeat(links_per_call),
        ")".repeat(links_per_call)
    );
    format!(
        "chain ::\n    | empty\n    | link chain
grow(n:n, s:chain):chain := ? =>
    = n 0n : s
    _ : grow (- n 1n) ({successor})
!^ =>
    a := grow {iterations}n empty
    {end}
"
    )
}

#[test]
fn growing_tail_values_check_actual_nominal_depth_before_use() {
    equivalent(
        &linked_sum(12, 4, "! print \"complete\""),
        Outcome::Ok("complete\n"),
        &[],
    );
    equivalent(
        &linked_sum(40, 8, "! print \"unreachable\""),
        Outcome::Fault {
            stdout: "",
            diagnostic: &["R0001", "recursive nominal value nesting limit"],
        },
        &[],
    );
}

#[test]
fn root_only_callbacks_return_closures_without_retaining_their_call_frames() {
    use flux_lang::{
        parser::parse,
        semantic::{prepare, Mode},
        FsInput, PresentationOptions, RuntimeOptions,
    };
    let run = |captured: &str, optimize| {
        let source = format!(
            r#"bias := 7z
make(x:z):z -> z := \k -> + k {captured}
! =>
    values := @: &make (.. 1z 2048z)
    (values, @ (?! (.: 2048n values)) 11z)
"#
        );
        let program = parse(&source).unwrap();
        let prepared = prepare(&program, Mode::Inspection).unwrap();
        prepared
            .view_presented_with_host_options(
                &mut FsInput,
                &mut std::io::empty(),
                &[],
                &mut Vec::new(),
                RuntimeOptions {
                    optimize,
                    ..Default::default()
                },
                PresentationOptions {
                    max_items: 3,
                    profile: true,
                    ..Default::default()
                },
            )
            .unwrap()
    };
    for optimize in [false, true] {
        let root = run("bias", optimize);
        let local = run("x", optimize);
        assert!(root.value.ends_with(", 18)"), "{}", root.value);
        assert!(local.value.ends_with(", 2059)"), "{}", local.value);
        assert!(root.stats.frames <= 4, "{:?}", root.stats);
        if optimize {
            // Ready scalar captures now own their backing, not the call frame.
            assert!(local.stats.frames <= 4, "{:?}", local.stats);
        } else {
            assert!(local.stats.frames >= 2048, "{:?}", local.stats);
        }
        assert_eq!(root.stats.work_used, local.stats.work_used);
        assert!(root.stats.tracked_peak_bytes.unwrap() < local.stats.tracked_peak_bytes.unwrap());
    }
}
