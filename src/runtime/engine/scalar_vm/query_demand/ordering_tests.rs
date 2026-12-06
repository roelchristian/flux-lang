//! Deferred ordering owns keys and resumes only its parked query cursor.
#[cfg(not(feature = "vm-only-qualification"))]
use crate::{
    parser,
    semantic::{prepare, Mode},
    FsInput,
};
use crate::{ExecutionBackend, RuntimeOptions};

const SMALL: &str = r#"<< query
rows := #: .{key := [1z 0z 1z 0z 1z], slot := [1z 2z 3z 2z 5z]}
id(value) := value
key(row:.{key:z,slot:z}):z := @ &id (.key row)
with_bias(bias:z,row:.{key:z,slot:z}):z := + bias (.key row)
capture(bias:z):(.{key:z,slot:z} -> z) := \row -> + bias (.key row)
bound := @ &with_bias 7z
source := query.from rows
computed := query.sort &key 0b source
captured := <: (capture 4z) source
prefixed := >: bound source
!^ =>
    ! print (.slot (query.run computed))
    ! print (.slot (query.run captured))
    ! print (.slot (query.run prefixed))
    ! print (.slot (query.run (query.limit 3n computed)))
    ! print (.slot (query.run computed))
    ! print (.slot (query.run (query.sort .slot 1b computed)))
"#;

const RECORD_ORDER: &str = r#"<< query
items := #: .{first := [3z 1z], second := [30z 10z]}
key(row:.{second:z,first:z}):z := .first row
drain(plan:query[.{first:~a,second:~a}]):#.{first:~a,second:~a} := query.run plan
ordered := query.sort &key 0b (query.from items)
!^ =>
    ! print "before"
    ! print (query.run ordered)
    ! print (drain ordered)
"#;

const BARRIERS: &str = r#"<< query
rows := #: .{key := [1z 0z 1z 0z], slot := [1z 2z 3z 2z]}
same(table:#.{slot:z,key:z}):#.{slot:z,key:z} := table
scores(table:#.{slot:z,key:z}):[z] := .slot table
second(row:(.{key:z,slot:z},z)):z := .2 row
source := query.from rows
sorted := query.sort .key 0b source
reshaped := query.reshape &same sorted
scored := query.window &scores source
!^ =>
    ! print (query.run (query.distinct sorted))
    ! print (query.run (query.sort .slot 1b (query.distinct source)))
    ! print (query.run (query.sort .slot 1b reshaped))
    ! print (query.run (query.limit 2n (query.sort &second 0b scored)))
    ! print (query.run (query.limit 0n sorted))
    ! print (query.run (query.sort .key 0b (query.limit 0n source)))
"#;

const NESTED: &str = r#"<< query
rows := #: .{key := [1z 0z 1z], slot := [1z 2z 3z]}
source := query.from rows
base := query.sort .key 0b source
key(row:.{key:z,slot:z}):z := + (.key row) (+/ (.key (query.run (query.limit 0n base))))
plan := query.sort &key 0b source
!^ =>
    ! print (query.run plan)
    ! print (query.run plan)
"#;

const KEY_FAULT: &str = r#"<< query
rows := #: .{key := [1z 0z 1z], slot := [1z 2z 3z]}
key(row:.{key:z,slot:z}):z := // 1z (- (.slot row) 2z)
plan := query.sort &key 0b (query.from rows)
!^ =>
    ! print "before"
    ! print (query.run (query.limit 0n plan))
"#;

const FILTER: &str = r#"<< query
rows := #: .{key := [2z 0z 1z], slot := [1z 2z 3z]}
id(value) := value
keep(row:.{slot:z,key:z}):b := @ &id (> (.key row) 0z)
fast(row:.{key:z,slot:z}):b := > (.key row) 0z
source := query.from rows
plan := query.filter &keep (query.sort .key 0b source)
!^ =>
    ! print (.slot (query.run plan))
    ! print (.slot (query.run plan))
    ! print (.slot (query.run (query.filter &fast source)))
    ! print (.slot (query.run (query.filter &keep (query.limit 0n source))))
"#;

const FILTER_FAULT: &str = r#"<< query
rows := #: .{key := [1z 0z 1z], slot := [1z 2z 3z]}
keep(row:.{key:z,slot:z}):b := > (// 1z (.key row)) 0z
plan := query.filter &keep (query.from rows)
!^ =>
    ! print "before"
    ! print (query.run (query.limit 0n plan))
"#;

const PROJECT: &str = r#"<< query
rows := #: .{key := [2z 0z 1z], slot := [1z 2z 3z]}
project(row:.{slot:z,key:z}):.{score:z,code:z} := .{score := + (.key row) 1z, code := .slot row}
alias(row:.{key:z,slot:z}):.{code:z,score:z} := .{code := .slot row, score := .key row}
keep(row:.{code:z,score:z}):b := > (.score row) 0z
source := query.from rows
computed := query.filter &keep (query.select &project source)
copied := query.filter &keep (query.select &alias source)
!^ =>
    ! print (query.run computed)
    ! print (.code (query.run copied))
    ! print (.code (query.run (query.select &project (query.limit 0n source))))
    ! print (query.run computed)
"#;

const PROJECT_FAULT: &str = r#"<< query
rows := #: .{key := [1z 0z 2z]}
project(row:.{key:z}):.{value:z} := .{value := // 1z (.key row)}
plan := query.select &project (query.from rows)
!^ =>
    ! print "before"
    ! print (query.run (query.limit 0n plan))
"#;

const JOIN: &str = r#"<< query
left := #: .{key := [2z 1z 2z], slot := [1z 2z 3z]}
right := #: .{key := [2z 2z], slot := [4z 5z]}
key(row:.{slot:z,key:z}):z := + (.key row) 0z
keep(row:.{key:z,slot:z}):b := > (.key row) 0z
copy(row:.{key:z,slot:z}):.{key:z,slot:z} := .{key := + (.key row) 0z, slot := .slot row}
l := query.select &copy (query.from left)
r := query.filter &keep (query.from right)
inner := query.join &key &key l r
outer := query.left &key &key l r
semi := query.semi &key &key l r
anti := query.anti &key &key l r
shared := query.semi &key &key semi semi
!^ =>
    ! print (# query.run inner)
    ! print (# query.run outer)
    ! print (.slot (query.run semi))
    ! print (.slot (query.run anti))
    ! print (.slot (query.run shared))
    ! print (# query.run inner)
"#;

const JOIN_FAULT: &str = r#"<< query
left := #: .{key := [1z]}
right := #: .{key := [0z]}
broken_key(row:.{key:z}):z := // 1z 0z
broken_row(row:.{key:z}):b := > (// 1z (.key row)) 0z
l := query.from left
r := query.filter &broken_row (query.from right)
plan := query.join &broken_key &broken_key l r
!^ =>
    ! print "before"
    ! print (query.run (query.limit 0n plan))
"#;

const AGGREGATE: &str = r#"<< query
rows := #: .{key := [2z 1z 2z 0z], slot := [3z 4z 5z 6z]}
key(row:.{slot:z,key:z}):z := + (.key row) 0z
summary(k:z, group:#.{key:z,slot:z}):.{bucket:z,total:z} :=
    .{bucket := k, total := +/ (.slot group)}
summarize(k:z):(#.{key:z,slot:z} -> .{bucket:z,total:z}) :=
    \group -> .{bucket := k, total := +/ (.slot group)}
source := query.from rows
plan := query.aggregate &key &summary source
projected := query.aggregate &.key &summarize source
!^ =>
    ! print (.bucket (query.run plan))
    ! print (.total (query.run projected))
    ! print (.total (query.run (query.aggregate &key &summary (query.limit 0n source))))
    ! print (.total (query.run plan))
"#;

#[cfg(not(feature = "vm-only-qualification"))]
const AGGREGATE_FAULT: &str = r#"<< query
rows := #: .{key := [1z 0z], slot := [3z 4z]}
key(row:.{key:z,slot:z}):z := // 1z (.key row)
summary(k:z, group:#.{key:z,slot:z}):.{bucket:z} :=
    .{bucket := // k 0z}
plan := query.aggregate &key &summary (query.from rows)
!^ =>
    ! print "before"
    ! print (query.run (query.limit 0n plan))
"#;

const PROFILE: &str = r#"<< query
rows := #: .{key := [2z 1z 2z], slot := [3z 4z 5z]}
key(row:.{key:z,slot:z}):z := + (.key row) 0z
same(table:#.{key:z,slot:z}):#.{key:z,slot:z} := table
source := query.from rows
ordered := query.sort &key 0b (query.reshape &same source)
!^ =>
    ! print (query.profile ordered)
    ! print (query.profile source)
    ! print (query.profile (query.limit 0n ordered))
    ! print (query.profile ordered)
"#;

#[cfg(not(feature = "vm-only-qualification"))]
const PROFILE_FAULT: &str = r#"<< query
rows := #: .{key := [1z 0z]}
key(row:.{key:z}):z := // 1z (.key row)
plan := query.sort &key 0b (query.from rows)
!^ =>
    ! print "before"
    ! print (query.profile plan)
"#;

const SHAPE: &str = r#"<< arr
<< query
erase(array:[|z]):[|z] := array
first(array:[|z | 2]):z := arr.get [1n] array
key(row:.{data:[|z],slot:z}):z := first (.data row)
rows := #[.{data := erase [|1z 2z], slot := 1z} .{data := erase [|3z], slot := 2z}]
plan := query.sort &key 0b (query.from rows)
!^ =>
    ! print "before"
    ! print (query.run plan)
"#;

const FACTORY_FAULT: &str = r#"<< query
make(bias:z):(.{key:z,slot:z} -> z) :=
    doomed := // bias 0z
    \row -> + doomed (.key row)
empty:#.{key:z,slot:z} := #: .{key := [], slot := []}
!^ =>
    ! print "before"
    ! print (query.run (query.sort (make 1z) 0b (query.from empty)))
"#;

fn mandatory(rows: usize) -> String {
    format!(
        r#"<< query
limited(plan:query[.{{key:z,slot:z}}]):#.{{key:z,slot:z}} := query.run (query.limit 3n plan)
samples := #[.{{key := % item 3z, slot := item}}; item: .. 1z {rows}z]
plan := >: .key (query.from samples)
result := .slot (limited plan)
!^ =>
    ! print result
    ! print (.slot (limited plan))
"#
    )
}

#[cfg(not(feature = "vm-only-qualification"))]
fn compare(source: &str, sweep: bool, expected: Option<&[u8]>) {
    use crate::{hir_eval::cancellation::during_poll_countdown, CancellationToken};
    let syntax = parser::parse(source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend, work| {
            let mut output = Vec::new();
            let result = backend.during(|| {
                prepared.run_with_host_execution_metrics(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut output,
                    RuntimeOptions {
                        optimize,
                        resources: crate::ResourcePolicy {
                            max_work: work,
                            ..crate::ResourcePolicy::default()
                        },
                    },
                    true,
                )
            });
            (result, output)
        };
        let (reference, output) = run(ExecutionBackend::Hir, usize::MAX);
        if let Some(expected) = expected {
            assert_eq!(output, expected);
        }
        let expected = (
            reference
                .as_ref()
                .map(|(out, _, _)| out.status)
                .map_err(Clone::clone),
            output,
        );
        let (actual, output) = run(ExecutionBackend::Vm, usize::MAX);
        assert_eq!(
            (
                actual
                    .as_ref()
                    .map(|(out, _, _)| out.status)
                    .map_err(Clone::clone),
                output
            ),
            expected,
            "optimize={optimize}, source={source}"
        );
        if let (Ok((_, _, work)), Ok((_, metrics, actual))) = (&reference, &actual) {
            assert_eq!(actual.unwrap().work_units, work.unwrap().work_units);
            assert!(metrics.vm_owned_query_materialize > 0);
            assert_eq!(
                metrics.vm_query_publications,
                metrics.vm_owned_query_materialize
            );
            assert_eq!(
                metrics.vm_query_callback_entries,
                metrics.vm_query_callback_returns
            );
            assert_eq!(metrics.hir_dispatches, 0);
            assert_eq!(metrics.hir_fallback_dispatches, 0);
            assert_eq!(metrics.hir_root_action_entries, 0);
            assert_eq!(metrics.vm_unsupported_routes, 0);
        }
        if !sweep {
            continue;
        }
        let mut reached = false;
        for work in 1..=4096 {
            let view = |backend| {
                let (result, output) = run(backend, work);
                (result.map(|(out, _, _)| out.status), output)
            };
            let reference = view(ExecutionBackend::Hir);
            assert_eq!(
                view(ExecutionBackend::Vm),
                reference,
                "optimize={optimize}, work={work}, source={source}"
            );
            if reference == expected {
                reached = true;
                break;
            }
        }
        assert!(reached, "work sweep must cover complete execution");
        let controlled = |backend: ExecutionBackend, cutoff| {
            let token = CancellationToken::new();
            let mut output = Vec::new();
            let mut execute = || {
                backend.during(|| {
                    prepared
                        .run_with_host_cancellation(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            &token,
                        )
                        .map(|out| out.status)
                })
            };
            let result = match cutoff {
                Some(poll) => during_poll_countdown(poll, execute),
                None => execute(),
            };
            (result, output)
        };
        let expected = controlled(ExecutionBackend::Hir, None);
        assert_eq!(controlled(ExecutionBackend::Vm, None), expected);
        let mut reached = false;
        for poll in 0..4096 {
            let reference = controlled(ExecutionBackend::Hir, Some(poll));
            assert_eq!(
                controlled(ExecutionBackend::Vm, Some(poll)),
                reference,
                "optimize={optimize}, poll={poll}, source={source}"
            );
            if reference == expected {
                reached = true;
                break;
            }
        }
        assert!(reached, "poll sweep must cover complete execution");
    }
}

#[cfg(not(feature = "vm-only-qualification"))]
#[test]
fn generic_query_ordering_preserves_every_work_and_cancellation_boundary() {
    for source in [
        SMALL,
        RECORD_ORDER,
        BARRIERS,
        NESTED,
        KEY_FAULT,
        SHAPE,
        FACTORY_FAULT,
    ] {
        compare(source, true, None);
    }
    compare(FILTER, true, Some(b"[3 1]\n[3 1]\n[1 3]\n[]\n"));
    compare(FILTER_FAULT, true, Some(b"before\n"));
    compare(PROJECT, true, None);
    compare(PROJECT_FAULT, true, Some(b"before\n"));
    compare(JOIN, true, Some(b"4\n5\n[1 3]\n[2]\n[1 3]\n4\n"));
    compare(JOIN_FAULT, true, Some(b"before\n"));
    compare(AGGREGATE, true, Some(b"[2 1 0]\n[8 4 6]\n[]\n[8 4 6]\n"));
    compare(AGGREGATE_FAULT, true, Some(b"before\n"));
    compare(PROFILE, true, None);
    compare(PROFILE_FAULT, true, Some(b"before\n"));
    let summary_fault = AGGREGATE_FAULT.replace("// 1z (.key row)", "+ (.key row) 0z");
    compare(&summary_fault, true, Some(b"before\n"));
    compare(&mandatory(12), true, Some(b"[3 6 9]\n[3 6 9]\n"));
}

#[cfg(not(feature = "vm-only-qualification"))]
#[test]
fn residual_query_ordering_preserves_work_and_key_faults() {
    let source = r#"<< query
rank(row:.{key:z, | ~rest}):z := // 1z (.key row)
choose(rows:#.{key:z, | ~r}):#.{key:z, | ~r} :=
    query.run (query.limit 1n (query.sort &rank 0b (query.from rows)))
ready := choose #[.{label := "one", key := 1z} .{label := "two", key := 2z}]
!^ =>
    ! print ready
    ! print (choose #[.{key := 5z, flag := 1b} .{key := 3z, flag := 0b}])
"#;
    compare(
        source,
        true,
        Some(b"#[{key := 2; label := two}]\n#[{key := 5; flag := 1b}]\n"),
    );
    let fault = source.replace("key := 5z", "key := 0z");
    compare(&fault, true, Some(b"#[{key := 2; label := two}]\n"));
}

#[cfg(not(feature = "vm-only-qualification"))]
#[test]
fn generic_query_ordering_qualifies_the_mandatory_six_thousand_rows_and_replay() {
    compare(&mandatory(6000), false, Some(b"[3 6 9]\n[3 6 9]\n"));
}

#[cfg(feature = "vm-only-qualification")]
#[test]
fn vm_only_generic_query_ordering_runs_without_recursive_hir() {
    for source in [
        SMALL.to_owned(),
        RECORD_ORDER.to_owned(),
        BARRIERS.to_owned(),
        NESTED.to_owned(),
        FILTER.to_owned(),
        PROJECT.to_owned(),
        JOIN.to_owned(),
        AGGREGATE.to_owned(),
        PROFILE.to_owned(),
        mandatory(6000),
    ] {
        for optimize in [false, true] {
            let output = ExecutionBackend::Vm
                .during(|| {
                    crate::run_source_with_options(
                        &source,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                    )
                })
                .unwrap();
            assert_eq!(output.status, 0);
            assert!(!output.stdout.is_empty());
        }
    }
}
