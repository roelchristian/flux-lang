//! Runtime execution, allocation and backend contracts, independent of CLI rendering.
//! The transition-specific instruction/ownership counts remain qualification evidence.
use crate::support::with_semantic_stack;
use flux_lang::{
    hir_eval::ExecutionMetrics,
    parser,
    semantic::{prepare, Mode, Prepared},
    ExecutionBackend::{self, Hir, Preview, Vm},
    FrameLimit, FsInput, RuntimeOptions,
};

#[derive(Clone, Copy)]
struct Policy {
    options: RuntimeOptions,
    backend: ExecutionBackend,
    frames: Option<usize>,
}

impl Policy {
    fn new(optimize: bool, backend: ExecutionBackend) -> Self {
        Self {
            options: RuntimeOptions {
                optimize,
                ..Default::default()
            },
            backend,
            frames: None,
        }
    }
    fn work(mut self, limit: usize) -> Self {
        self.options.resources.max_work = limit;
        self
    }
    fn depth(mut self, limit: u16) -> Self {
        self.options.resources.max_depth = limit;
        self
    }
    fn bits(mut self, limit: u64) -> Self {
        self.options.resources.max_exact_bits = limit;
        self
    }
    fn frames(mut self, limit: usize) -> Self {
        self.frames = Some(limit);
        self
    }
}

#[derive(Debug)]
struct Observation {
    completion: Result<u8, String>,
    stdout: Vec<u8>,
    counters: Option<ExecutionMetrics>,
    work: Option<usize>,
}

impl Observation {
    fn success(&self) -> bool {
        self.completion == Ok(0)
    }
    fn error(&self) -> &str {
        self.completion.as_ref().unwrap_err()
    }
    fn metrics(&self) -> ExecutionMetrics {
        self.counters.expect("successful measured execution")
    }
    fn work(&self) -> usize {
        self.work.expect("successful measured work accounting")
    }
}

struct Runtime<'a> {
    source: &'a str,
    prepared: Prepared<'a>,
}

// Admit once per fixture and execute the same checked graph with explicit policies.
// The worker has the same room as the existing deep in-process semantic fixtures;
// backend/frame scopes are created inside it and each run has a fresh host/output.
fn case(source: &str, test: impl FnOnce(Runtime<'_>) + Send) {
    with_semantic_stack(move || {
        let parsed = parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        test(Runtime { source, prepared });
    });
}

impl Runtime<'_> {
    fn execute(&self, policy: Policy, observed: bool) -> Observation {
        let mut stdout = Vec::new();
        let mut counters = None;
        let mut work = None;
        let mut run = || {
            policy.backend.during(|| {
                if observed {
                    self.prepared
                        .run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut stdout,
                            policy.options,
                            true,
                        )
                        .map(|(output, execution, numerical)| {
                            counters = Some(execution);
                            work = Some(numerical.expect("numerical metrics enabled").work_units);
                            output.status
                        })
                } else {
                    self.prepared
                        .run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut stdout,
                            policy.options,
                        )
                        .map(|output| output.status)
                }
            })
        };
        let result = if let Some(limit) = policy.frames {
            FrameLimit::new(limit).unwrap().during(run)
        } else {
            run()
        };
        Observation {
            completion: result.map_err(|error| error.diagnostic("test.flx", self.source)),
            stdout,
            counters,
            work,
        }
    }
    fn run(&self, policy: Policy) -> Observation {
        self.execute(policy, false)
    }
    fn measure(&self, policy: Policy) -> Observation {
        self.execute(policy, true)
    }
}

#[test]
fn compact_scalar_witnesses_preserve_structural_rows() {
    case(
        r#"
inc(x:z):z := + x 1z
identity(x) := x
forward(f:~a -> ~a, xs:[~a]):[~a] := @: f xs
name(x:.{ key:s, | ~row }):s := .key x
!^ =>
    ! print (inc 5z, forward &identity [2z 3z 4z], forward &identity [1r 2r], name .{ note := 1b, key := "row" })
"#,
        |runtime| {
            for optimize in [false, true] {
                let output = runtime.measure(Policy::new(optimize, Hir));
                assert!(output.success(), "{output:?}");
                assert_eq!(output.stdout, b"(6, [2 3 4], [1 2], row)\n");
                let counters = output.metrics();
                assert_eq!(counters.closed_instance_calls, 1);
                assert_eq!(counters.compact_instance_frames, 5);
                assert_eq!(counters.structural_instance_frames, 3);
                assert_eq!(counters.instance_frames, 8);
            }
        },
    );
}

#[test]
fn compact_builtin_constructor_heads_do_not_dispatch_structural_instances() {
    case(
        r#"
inject(x: ~a): ~m[~a] | applicative ~m := @1 x
maybe: ?z := inject 3z
items: [z] := inject 5z
deferred: !z := inject 7z
!^ =>
    ! print (maybe, items, ! deferred)
"#,
        |runtime| {
            for optimize in [false, true] {
                let output = runtime.measure(Policy::new(optimize, Hir));
                assert!(output.success(), "{output:?}");
                assert_eq!(output.stdout, b"(?1 3, [5], 7)\n");
                assert_eq!(output.metrics().compact_instance_frames, 3);
                assert_eq!(output.metrics().structural_instance_calls, 0);
            }
        },
    );
}

#[test]
fn inline_argument_bundles_elide_only_transient_scalar_prefixes() {
    case(
        r#"
inc(x:z):z := + x 1z
add(a:z,b:z):z := + a b
saved := @ add 100z
!^ =>
    ! print (inc 4z, add 1z 2z, @ inc 5z, @@2 add 6z 7z, @ saved 1z)
    ! print (@: inc [2z 3z])
    ! print (@:2 add [1z 2z 3z] [4z 5z 6z])
"#,
        |runtime| {
            for optimize in [false, true] {
                let policy = Policy::new(optimize, Hir);
                let observed = runtime.measure(policy);
                assert!(observed.success(), "{observed:?}");
                assert_eq!(observed.stdout, b"(5, 3, 6, 13, 101)\n[3 4]\n[5 7 9]\n");
                let counters = observed.metrics();
                assert_eq!(counters.elided_scalar_prefixes, 4);
                assert_eq!(counters.partial_backings, 1);
                assert_eq!(counters.checked_unary_value_buffers, 0);
                assert_eq!(counters.inline_user_value_bundles, 9);
                assert_eq!(counters.inline_user_type_bundles, 9);
                for (budget, ok) in [(observed.work(), true), (observed.work() - 1, false)] {
                    let run = runtime.run(policy.work(budget));
                    assert_eq!(run.success(), ok, "{run:?}");
                    if ok {
                        assert_eq!(run.stdout, observed.stdout);
                    } else {
                        assert!(run.error().contains("limit exhausted"));
                    }
                }
            }
        },
    );
}

#[test]
fn scalar_recursion_uses_slots_without_symbol_or_parent_search() {
    case(
        r#"
offset := 7z
loop(n:n, acc:z):z := ? =>
    = n 0n : + acc offset
    _ : loop (- n 1n) (+ acc 1z)
!^ =>
    ! print loop 1000n 0z
"#,
        |runtime| {
            for optimize in [false, true] {
                let output = runtime.measure(Policy::new(optimize, Hir).frames(8));
                assert!(output.success(), "{output:?}");
                assert_eq!(output.stdout, b"1007\n");
                let counters = output.metrics();
                assert_eq!(counters.lexical_lookups, counters.lexical_slot_reads);
                assert!(counters.lexical_slot_reads > 4000);
                assert_eq!(counters.lexical_symbol_lookups, 0);
                assert_eq!(counters.lexical_frame_probes, 0);
                assert_eq!(counters.reused_lexical_slot_buffers, 1000);
            }
        },
    );
}

#[test]
fn captured_shadowed_locals_preserve_match_stages() {
    case(
        r#"
offset := 7z
produce(x:z):z -> z :=
    saved := + x offset
    local(x:z):z := + saved x
    &local
!^ =>
    f := produce 5z
    picked := ?= [4z 6z] =>
        [] : 0z
        [head | _] : | =>
            head
            + $ 2z
    ! print (@ f 3z, picked)
"#,
        |runtime| {
            for optimize in [false, true] {
                let output = runtime.run(Policy::new(optimize, Hir));
                assert!(output.success(), "{output:?}");
                assert_eq!(output.stdout, b"(15, 6)\n");
            }
        },
    );
}

#[test]
fn escaping_named_callables_reclaim_unrelated_locals() {
    case(
        include_str!("../fixtures/embedding/captured-callback.flx"),
        |runtime| {
            let reference = runtime.measure(Policy::new(false, Hir).frames(1000));
            let candidate = runtime.measure(Policy::new(true, Hir).frames(12));
            for output in [&reference, &candidate] {
                assert!(output.success(), "{output:?}");
                assert_eq!(output.stdout, b"123900\n");
            }
            assert_eq!(reference.metrics().owned_capture_environments, 0);
            assert_eq!(candidate.metrics().owned_capture_environments, 200);
            assert!(candidate.metrics().owned_capture_reclaims >= 200);
            let rejected = runtime.run(Policy::new(false, Hir).frames(12));
            assert!(!rejected.success());
            assert!(rejected.error().contains("live lexical frame limit"));
        },
    );
}

#[test]
fn ready_and_deferred_aliases_survive_actions_and_escapes() {
    case(
        r#"
<< "res"
make(x:z):!(z^ioerr) := !^ =>
    ^? (! (print x))
    + x 1z
late(x:z):z -> z := =>
    alias := &future
    base := + x 1z
    future(y:z):z := + base y
    alias
recursive(base:z):n -> z := =>
    local(k:n):z := ? =>
        = k 0n : base
        _ : local (- k 1n)
    &local
throw(x:z):z^(z->z) := ^ =>
    ^: (\y -> + x y)
apply(f:z->z):z := @ f 10z
!^ =>
    pair := (make 3z, make 9z)
    ! print "before"
    a := ^? (! (.1 pair))
    b := ^? (! (.2 pair))
    ! print (a, b, @ (late 4z) 8z, @ (recursive 43z) 6n)
    ! print (res.maperr &apply (throw 2z))
"#,
        |runtime| {
            for optimize in [false, true] {
                let output = runtime.run(Policy::new(optimize, Hir));
                assert!(output.success(), "{output:?}");
                assert_eq!(output.stdout, b"before\n3\n9\n(4, 10, 13, 43)\nerr 12\n");
            }
        },
    );
}

#[test]
fn transitive_and_aggregate_aliases_preserve_captures() {
    case(
        r#"
<< stream
box ::
    | kept (z -> z)
stash(x:z): box := kept (\y -> + x y)
record(x:z): .{f:z -> z} := .{f := (\y -> + x y)}
dict(x:z) := #{ 1z : (\y -> + x y) }
nested(x:z): z -> z -> z := \y -> (\z -> + x (+ y z))
polymorphic(x:~a): z -> ~a := \v -> x
collect_later(x:z): stream[z] := stream.map (\y -> + x y) (stream.from [6z 7z])
unbox(b:box):z := ?= b =>
    (kept f): @ f 10z
!^ =>
    ! print (unbox (stash 4z))
    ! print (@ (.f (record 5z)) 10z)
    ! print (@ (?! (.: 1z (dict 6z))) 10z)
    ! print (@@2 (nested 7z) 10z 11z)
    ! print (@ (polymorphic "evidence") 10z)
    ! print (stream.collect (collect_later 8z))
"#,
        |runtime| {
            for optimize in [false, true] {
                let output = runtime.run(Policy::new(optimize, Hir));
                assert!(output.success(), "{output:?}");
                assert_eq!(output.stdout, b"14\n15\n16\n28\nevidence\n[14 15]\n");
            }
        },
    );
}

#[test]
fn partial_captures_elide_wide_argument_buffers() {
    case(
        include_str!("../fixtures/functions/indirect-calls.flx"),
        |runtime| {
            for optimize in [false, true] {
                let reference = runtime.measure(Policy::new(optimize, Hir));
                let vm = runtime.measure(Policy::new(optimize, Preview));
                assert!(reference.success(), "{reference:?}");
                assert!(vm.success(), "{vm:?}");
                assert_eq!(reference.stdout, vm.stdout);
                assert!(vm.stdout.starts_with(b"21\n42\n55\n"));
                let a = reference.metrics();
                let b = vm.metrics();
                assert_eq!(b.vm_direct_calls, 1);
                // Ordinary eager startup owns this call without requiring
                // the former scalar register-only specialization.
                assert_eq!(b.vm_register_calls, 0);
                assert_eq!(b.vm_indirect_calls, 5);
                assert_eq!(b.vm_partial_calls, 2);
                assert_eq!(b.vm_tail_transfers, 2);
                assert_eq!(b.partial_backings, 2);
                assert_eq!(vm.work(), reference.work());
                assert_eq!(b.call_preparations, a.call_preparations);
                assert_eq!(
                    b.direct_value_buffers + b.vm_inline_scalar_calls,
                    a.direct_value_buffers
                );
            }
        },
    );
}

#[test]
fn inline_scalar_kernels_preserve_ownership_and_every_work_cutoff() {
    case(
        r#"<< math
value(x:z):z := + (| (-: x)) (// 9z 2z)
exact(a:z, b:z):b := && (== a a) (&& (/= a b) (<= a b))
real(a:r):b := == (math.sqrt a) 3r
! =>
    ? =>
        && (== (value -6z) 10z)
            (&& (real 9r)
                (exact 1234567890123456789012345678901234567890z 1234567890123456789012345678901234567891z)) : 0n
        _ : 1n
"#,
        |runtime| {
            for optimize in [false, true] {
                let reference = runtime.measure(Policy::new(optimize, Hir));
                let vm = runtime.measure(Policy::new(optimize, Vm));
                assert!(reference.success(), "{reference:?}");
                assert!(vm.success(), "{vm:?}");
                assert!(reference.stdout.is_empty() && vm.stdout.is_empty());
                let a = reference.metrics();
                let b = vm.metrics();
                assert_eq!(b.vm_image_entries, 1);
                assert_eq!(b.hir_dispatches, 0);
                assert_eq!(b.hir_fallback_dispatches, 0);
                assert_eq!(a.vm_inline_scalar_calls, 0);
                assert!(b.vm_inline_scalar_calls > 8);
                assert_eq!(b.direct_value_buffers, 0);
                assert_eq!(a.direct_value_buffers, b.vm_inline_scalar_calls);
                let spent = reference.work();
                assert_eq!(vm.work(), spent);
                for limit in 1..=spent {
                    let reference = runtime.run(Policy::new(optimize, Hir).work(limit));
                    let vm = runtime.run(Policy::new(optimize, Vm).work(limit));
                    assert_eq!(reference.completion, vm.completion, "work={limit}");
                    assert_eq!(reference.stdout, vm.stdout, "work={limit}");
                    assert_eq!(vm.success(), limit == spent, "work={limit}");
                }
            }
        },
    );
}

#[test]
fn inline_scalar_left_widening_failure_precedes_right_zero() {
    case(
        r#"fail(x:z):z := * (* x x) (// 1z 0z)
! =>
    ? =>
        == (fail 8z) 0z : 0n
        _ : 1n
"#,
        |runtime| {
            for optimize in [false, true] {
                for (bits, expected) in [
                    (6, ":1:18: R0001: exact numeric resource bit limit exceeded"),
                    (1024, ":1:26: R0001: division by zero"),
                ] {
                    let reference = runtime.run(Policy::new(optimize, Hir).bits(bits));
                    let vm = runtime.run(Policy::new(optimize, Vm).bits(bits));
                    assert!(vm.completion.is_err());
                    assert!(vm.stdout.is_empty());
                    assert_eq!(reference.completion, vm.completion);
                    assert_eq!(reference.stdout, vm.stdout);
                    assert!(vm.error().contains(expected), "{}", vm.error());
                }
            }
        },
    );
}

#[test]
fn borrowed_small_calls_preserve_partials_ownership_and_every_limit() {
    case(
        r#"inc(x:z):z := + x 1z
sum(a:z, b:z):z := + a b
apply_closed(x:z):z := @ &inc x
! =>
    ? =>
        == (+ (apply_closed (sum 2z 3z)) (@ (@ &sum 5z) 7z)) 18z : 0n
        _ : 1n
"#,
        |runtime| {
            for optimize in [false, true] {
                let reference = runtime.measure(Policy::new(optimize, Hir));
                let vm = runtime.measure(Policy::new(optimize, Vm));
                assert!(reference.success(), "{reference:?}");
                assert!(vm.success(), "{vm:?}");
                assert!(reference.stdout.is_empty() && vm.stdout.is_empty());
                let a = reference.metrics();
                let b = vm.metrics();
                assert_eq!(b.vm_image_entries, 1);
                assert_eq!(b.hir_dispatches, 0);
                assert_eq!(b.hir_fallback_dispatches, 0);
                assert_eq!(b.vm_direct_calls, 2);
                assert_eq!(b.vm_indirect_calls, 3);
                assert_eq!(b.vm_borrowed_small_direct_calls, 2);
                assert_eq!(b.vm_borrowed_small_indirect_calls, 1);
                assert_eq!(b.vm_partial_calls, 1);
                assert_eq!(b.partial_backings, 1);
                assert_eq!(b.vm_register_calls, 0);
                assert_eq!(b.inline_user_value_bundles, 3);
                assert_eq!(a.inline_user_type_bundles, 3);
                assert_eq!(b.inline_user_type_bundles, 0);
                assert_eq!(a.shared_callable_copies, 2);
                assert_eq!(b.shared_callable_copies, 0);
                assert_eq!(a.call_preparations, b.call_preparations);
                let work = reference.work();
                assert_eq!(vm.work(), work);
                let limits = (1..=work)
                    .map(|n| (Some(n), None, n == work))
                    .chain((1..=8).map(|n| (None, Some(n), n >= 6)));
                for (work, depth, success) in limits {
                    let policy = |backend| {
                        let mut policy = Policy::new(optimize, backend);
                        if let Some(work) = work {
                            policy = policy.work(work);
                        }
                        if let Some(depth) = depth {
                            policy = policy.depth(depth);
                        }
                        policy
                    };
                    let reference = runtime.run(policy(Hir));
                    let vm = runtime.run(policy(Vm));
                    assert_eq!(
                        reference.completion, vm.completion,
                        "work={work:?}, depth={depth:?}"
                    );
                    assert_eq!(
                        reference.stdout, vm.stdout,
                        "work={work:?}, depth={depth:?}"
                    );
                    assert_eq!(vm.success(), success, "work={work:?}, depth={depth:?}");
                }
            }
        },
    );
}

#[test]
fn vm_captures_preserve_owned_linked_and_compact_instance_evidence() {
    let cases = [
        (
            include_str!("../fixtures/vm-captura/escaping.flx"),
            &b"before\n(15, 38, 21, 12)\n"[..],
            true,
        ),
        (
            include_str!("../fixtures/vm-captura/groups.flx"),
            &b"(16, 37, 11, 13)\n"[..],
            false,
        ),
        (
            include_str!("../fixtures/vm-captura/evidence.flx"),
            &b"11\n5\nb\n1b\n[2]\n"[..],
            false,
        ),
        (
            include_str!("../fixtures/vm-captura/strict_and_scoped.flx"),
            &b"12\n"[..],
            true,
        ),
    ];
    for (index, (source, expected, owns)) in cases.into_iter().enumerate() {
        case(source, move |runtime| {
            for optimize in [false, true] {
                let original = runtime.measure(Policy::new(optimize, Hir));
                let candidate = runtime.measure(Policy::new(optimize, Preview));
                for output in [&original, &candidate] {
                    assert!(output.success(), "{output:?}");
                    assert_eq!(output.stdout, expected);
                }
                assert_eq!(original.metrics().scalar_vm_instructions, 0);
                assert!(candidate.metrics().scalar_vm_instructions > 0);
                assert_eq!(candidate.work(), original.work());
                let counters = candidate.metrics();
                if owns && optimize {
                    assert_eq!(
                        counters.vm_owned_capture_reads,
                        if index == 0 { 4 } else { 1 }
                    );
                } else if index != 2 {
                    assert!(counters.vm_linked_capture_reads > 0);
                }
                if index == 1 {
                    assert_eq!(counters.vm_direct_calls, 10);
                }
                if index == 2 {
                    assert_eq!(counters.vm_compact_body_entries, 4);
                    assert_eq!(counters.vm_evidence_declines, 1);
                }
                // Uninstrumented entry must agree with observed execution too.
                for backend in [Hir, Preview] {
                    let output = runtime.run(Policy::new(optimize, backend));
                    assert!(output.success(), "{output:?}");
                    assert_eq!(output.stdout, expected);
                }
            }
        });
    }
}

#[test]
fn vm_capture_fault_origin_does_not_replay_effects() {
    case(
        include_str!("../fixtures/vm-captura/fault.flx"),
        |runtime| {
            for optimize in [false, true] {
                let reference = runtime.run(Policy::new(optimize, Hir).bits(6));
                let candidate = runtime.run(Policy::new(optimize, Preview).bits(6));
                assert!(!candidate.success());
                assert_eq!(reference.completion, candidate.completion);
                assert_eq!(reference.stdout, b"before\n");
                assert_eq!(reference.stdout, candidate.stdout);
                assert!(candidate.error().contains("division by zero"));
            }
        },
    );
}
