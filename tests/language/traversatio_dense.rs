use super::fixture::{rejects_canonical, Fixture};
use flux_lang::{run_source_with_options, ResourcePolicy, RuntimeOptions};

const STRICT: &str = r#"
step(x:z): ?q := ?1 (/ x 2z)
failed(x:z): z^s := ? (= x 3z) (^0 "first") (^1 (// 7z (- x 2z)))
fatal(x:z): ?z := ?1 (// 1z (- x x))
walk : (z -> ?q) -> [|z] -> ?([|q]) := &@>/
gather : [|?z] -> ?([|z]) := &@//
view := |: [|[1z 2z] [3z 4z]]
mapped := @>/ step view
referred := @@2 walk &step view
collected := @ gather [|[?1 7z ?1 8z] [?1 9z ?1 10z]]
stop := @>/ failed view
scalar := @>/ step (#* [] [4z])
empty:[|z] := #* [2n 0n] []
skipped := @>/ fatal empty
!^ =>
    ! print (#. (?! mapped), ,. (?! mapped), ,. (?! referred), ,. (?! collected))
    ! print (stop, #. (?! scalar), ,. (?! scalar), #. (?! skipped), ,. (?! skipped))
"#;

#[test]
fn strict_dense_traversal_preserves_view_order_shape_and_first_failure() {
    let expected =
        "([2 2], [1/2 3/2 1 2], [1/2 3/2 1 2], [7 8 9 10])\n(err first, [], [2], [2 0], [])\n";
    Fixture::canonical(STRICT).accepts("", expected);
    for optimize in [false, true] {
        let outcome = run_source_with_options(
            STRICT,
            RuntimeOptions {
                optimize,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(outcome.stdout, expected);
    }
}

const ACTIONS: &str = r#"
<< act
step(x:z): !z := ! =>
    stamp := ! print x
    + x 1z
raw_stop(x:z): !?z := ! =>
    stamp := ! print x
    ? (= x 3z) ?0 (?1 (// 7z (- x 2z)))
stop(x:z): !<?z> := !< (raw_stop x)
walk : (z -> !z) -> [|z] -> !([|z]) := &@>/
later := @@2 walk &step (|: [|[1z 2z] [3z 4z]])
failed := @>/ stop (|: [|[1z 2z] [3z 4z]])
gathered := @// [|[act.pure 2z act.pure 3z]]
!^ =>
    ! print "before"
    first := ! later
    second := ! later
    ! print (#. first, ,. first, ,. second)
    ! print (! failed)
    ! print (,. (! gathered))
"#;

#[test]
fn dense_action_plan_is_suspended_replayable_and_stops_before_later_effects() {
    let expected =
        "before\n1\n3\n2\n4\n1\n3\n2\n4\n([2 2], [2 4 3 5], [2 4 3 5])\n1\n3\n?0\n[2 3]\n";
    Fixture::canonical(ACTIONS).accepts("", expected);
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..Default::default()
        };
        assert_eq!(
            run_source_with_options(ACTIONS, options).unwrap().stdout,
            expected
        );
        let low = RuntimeOptions {
            resources: ResourcePolicy {
                max_work: 15,
                ..Default::default()
            },
            ..options
        };
        let error = run_source_with_options(ACTIONS, low).unwrap_err();
        assert!(
            error.message.contains("execution limit exhausted"),
            "{error}"
        );
    }
}

#[test]
fn dense_traversal_keeps_abstract_and_cartesian_effects_out_of_admission() {
    rejects_canonical(
        "choices(x:z):[z] := [x x]\nresult := @>/ choices [|1z 2z]\n",
        &["dense traversal", "ordered effect"],
    );
    rejects_canonical(
        "walk(f:~a -> ~m[~b], a:[|~a]): ~m[[|~b]] | traversal ~m := @>/ f a\n",
        &["dense traversal", "concrete"],
    );
    rejects_canonical(
        "walk : (z -> [z]) -> [|z] -> [[|z]] := &@>/\n",
        &["dense traversal", "ordered effect"],
    );
}

#[test]
fn cancellation_inside_dense_action_does_not_pull_another_logical_cell() {
    use flux_lang::{
        parser,
        semantic::{prepare, Mode},
        CancellationToken, OpenedInput, RuntimeInput,
    };
    use std::io::{self, Cursor};
    struct Input<'a> {
        token: &'a CancellationToken,
        opens: usize,
    }

    impl RuntimeInput for Input<'_> {
        fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
            assert_eq!(path, "virtual/first");
            self.opens += 1;
            self.token.cancel();
            Ok(OpenedInput {
                reader: Box::new(Cursor::new(b"unread")),
                byte_len: Some(6),
            })
        }
    }

    let source = r#"
<< io
later := @>/ io.read [|["virtual/first" "virtual/not-opened"]]
!^ =>
    ! print "before"
    result := ! later
    ! print (#. result)
"#;
    let parsed = parser::parse(source).unwrap();
    let checked = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let token = CancellationToken::new();
        let mut host = Input {
            token: &token,
            opens: 0,
        };
        let mut output = Vec::new();
        let error = checked
            .run_with_host_cancellation(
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
        assert_eq!(error.message, "R0001: execution cancelled");
        assert_eq!(host.opens, 1);
        assert_eq!(output, b"before\n");
    }
}

#[test]
fn strict_dense_traversal_only_refines_success_to_the_source_shape() {
    Fixture::canonical(
        r#"
validate(x: z): z ^ s := ? (>= x 0z) (^1 (+ x 1z)) (^0 "negative")
maybe(x: z): ?z := ? (>= x 0z) (?1 (+ x 1z)) ?0
result_grid(xs: [|z | ~m ~n]): [|z | ~m ~n] ^ s := @>/ validate xs
optional_grid(xs: [|z | ~m ~n]): ?[|z | ~m ~n] := @>/ maybe xs
collect_grid(xs: [|?z | ~m ~n]): ?[|z | ~m ~n] := @// xs
collect_result(xs: [|z ^ [|z] | ~m ~n]): [|z | ~m ~n] ^ [|z] := @// xs
empty : [|z | 0 2] := #* [0n 2n] []
!^ =>
    ! print (result_grid [|[1z 2z]])
    ! print (#. (?! (optional_grid empty)))
    ! print (result_grid [|[-1z 2z]])
    ! print (optional_grid [|[-1z 2z]])
    ! print (#. (?! (collect_grid [|[?1 1z ?1 2z]])))
    ! print (collect_result [|[^1 1z ^1 2z]], collect_result [|[^0 [|7z] ^1 2z]])
"#,
    )
    .accepts("", "ok array [1 2] [2 3]\n[0 2]\nerr negative\n?0\n[1 2]\n(ok array [1 2] [1 2], err array [1] [7])\n");

    rejects_canonical(
        "cell(x:z): z ^ s := ^1 x\nwalk(xs:[|z | 1 2]): [|z | 2 1] ^ s := @>/ cell xs\n",
        &["array result shape", "not established"],
    );
    rejects_canonical(
        "cell(x:z): z ^ [|z] := ^0 [|1z]\nwalk(xs:[|z | 1 2]): [|z | 1 2] ^ [|z | 1 2] := @>/ cell xs\n",
        &["array result shape", "not established"],
    );
}

#[test]
fn strict_partial_effects_stop_at_the_same_prefix_for_sequence_and_dense() {
    let source = r#"
optional(x:z): ?z := ? (= x 2z) ?0 (?1 (// 9z (- x 3z)))
result(x:z): z^s := ? (= x 2z) (^0 "stop") (^1 (// 9z (- x 3z)))
sequence := [1z 2z 3z]
dense := [|[1z 2z 3z]]
opt_sequence := @>/ optional sequence
opt_dense := @>/ optional dense
res_sequence := @>/ result sequence
res_dense := @>/ result dense
col_sequence : ?[z] := @// [?1 1z ?0 ?1 3z]
col_dense : ?([|z]) := @// [|[?1 1z ?0 ?1 3z]]
!^ =>
    ! print (opt_sequence, opt_dense, res_sequence, res_dense, col_sequence, col_dense)
"#;
    let expected = "(?0, ?0, err stop, err stop, ?0, ?0)\n";
    Fixture::canonical(source).accepts("", expected);
    for optimize in [false, true] {
        let outcome = run_source_with_options(
            source,
            RuntimeOptions {
                optimize,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(outcome.stdout, expected);
    }
}
