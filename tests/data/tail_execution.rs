//! Run the same admitted HIR via both CLI paths and execution policies. A
//! process abort (e.g. host stack exhaustion) is not a resource diagnostic.
use super::specialised_arrays::{equivalent, Outcome};

const LOOP_POLICY: &[(&str, &str)] = &[
    ("FLUX_MAX_DEPTH", "12"),
    ("FLUX_MAX_MEMORY", "8192"),
    ("FLUX_MAX_WORK", "3500000"),
];

#[test]
fn checked_tail_calls_reuse_scalar_activations_through_lexical_closures_and_tuple_apply() {
    equivalent(
        r#"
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
!^ =>
    ! print run 100000n
"#,
        Outcome::Ok("100000\n"),
        LOOP_POLICY,
    );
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
        parser::parse,
        semantic::{prepare, Mode, Policy},
        FsInput, ResourcePolicy, RuntimeOptions,
    };
    fn run(n: usize, optimize: bool) -> flux_lang::EvaluationStats {
        let source = format!("loop(n:n,acc:n):n := ?{{ = n 0n : acc; _ : loop (- n 1n) (+ acc 1n); }}; !{{loop {n}n 0n}};");
        let program = parse(&source).unwrap();
        let prepared = prepare(&program, Mode::Inspection, Policy::TypedOnly).unwrap();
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
            "f(n:n):n := ?{ = n 0n : 0n; _ : + 1n f (- n 1n); }; !^{ ! print f 100000n; };",
            "f(n:n):n := ?{ = n 0n : 0n; _ : +/ (@: &f [(- n 1n)]); }; !^{ ! print f 100000n; };",
            "go(n:n):!(()^ioerr) := !^{ ! go (+ n 1n); }; !^{ ! go 0n; };",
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
