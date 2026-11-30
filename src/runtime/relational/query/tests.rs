use crate::{
    hir::HirProgram,
    hir_eval::{run_with_options, ResourcePolicy, RuntimeOptions},
    parser,
    semantic::{self, Mode, Policy},
};

fn checked(source: &str) -> HirProgram {
    let parsed = parser::parse_historical(source).unwrap();
    semantic::prepare(&parsed, Mode::Script, Policy::TypedOnly)
        .unwrap()
        .hir()
        .unwrap()
        .clone()
}

#[test]
fn deferred_field_projection_filter_and_limit_match_eager_order() {
    let program = checked(
        r#"
<< "query";
<< "df";
row :: { id:n; signal:r; use:b; };
t:#row := #: [row { id:=1n; signal:=4r; use:=1b; }
             row { id:=2n; signal:=-3r; use:=1b; }
             row { id:=3n; signal:=5r; use:=0b; }
             row { id:=4n; signal:=8r; use:=1b; }];
project(x:row) := .{keep:=.use x; reading:=.signal x; code:=.id x;};
positive(x:.{keep:b; reading:r; code:n;}):b := ?{
    .keep x : > (:r .reading x) 0r;
    _ : 0b;
};
p := query.select &project (query.from t);
p2 := query.filter &positive p;
p3 := query.limit 1n (query.sort &.code 1b p2);
!^{
    ! print (:# query.run p3);
    ! print (:# [: 1n (<: &.code (?: &positive (df.select &project t))));
};
"#,
    );
    for optimize in [true, false] {
        let output = run_with_options(
            &program,
            RuntimeOptions {
                optimize,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            output.stdout,
            "[{keep := 1b; reading := 8; code := 4}]\n[{keep := 1b; reading := 8; code := 4}]\n"
        );
    }
}

#[test]
fn query_descriptions_do_not_force_partial_callbacks() {
    let program = checked(
        r#"
<< "query";
row :: { x:q; };
t:#row := #: [row { x:=0q; }];
divide(r:row) := .{ y := / 1q .x r; };
p := query.select &divide (query.from t);
!^{ ! print (query.explain p); };
"#,
    );
    let output = run_with_options(&program, RuntimeOptions::default()).unwrap();
    assert!(output.stdout.contains("Project"));
    assert!(output.stdout.contains("Source"));
}

#[test]
fn upstream_partial_stage_is_not_skipped_by_filter_or_limit() {
    let program = checked(
        r#"
<< "query";
row :: { x:q; };
t:#row := #: [row {x:=1q;} row {x:=0q;}];
p := query.select (\r -> .{ y := / 1q .x r; }) (query.from t);
p2 := query.limit 1n (query.filter (\r -> > .y r 0q) p);
!^{ ! print (query.run p2); };
"#,
    );
    for optimize in [true, false] {
        let err = run_with_options(
            &program,
            RuntimeOptions {
                optimize,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.message.contains("division by zero"), "{}", err.message);
    }
}

#[test]
fn proof_admission_does_not_move_first_fuel_failure() {
    let program = checked(
        r#"
<< "query";
tab := #: .{ value:=[1r -3r 4r 2r]; keep:=[1b 1b 0b 1b]; };
rename(x:.{value:r; keep:b;}) := .{ valid:=.keep x; sample:=.value x; };
positive(x:.{ valid:b; sample:r; }):b := ?{
    .valid x : > .sample x 0r;
    _ : 0b;
};
p := query.filter &positive (query.select &rename (query.from tab));
!^{ ! print (:# query.run p); };
"#,
    );
    let run = |optimize, max_work| {
        run_with_options(
            &program,
            RuntimeOptions {
                optimize,
                resources: ResourcePolicy {
                    max_work,
                    ..Default::default()
                },
            },
        )
        .map(|o| o.stdout)
        .map_err(|e| (e.start, e.message))
    };
    for budget in 1..220 {
        assert_eq!(run(true, budget), run(false, budget), "fuel {budget}");
    }
}

#[test]
fn deferred_joins_and_groups_reuse_stable_eager_key_order() {
    let program = checked(
        r#"
<< "query";
<< "df";
lrow :: { id:n; x:q; };
rrow :: { id:n; y:q; };
lt:#lrow := #: [lrow {id:=2n; x:=3q;}
                lrow {id:=1n; x:=4q;}
                lrow {id:=2n; x:=5q;}];
rt:#rrow := #: [rrow {id:=2n; y:=6q;}
                rrow {id:=2n; y:=7q;}];
summ(k:n,t:#lrow) := .{ id:=k; nrows:=# t; total:=+/ .x t; };
ql := query.from lt;
qr := query.from rt;
join := query.run (query.left &.id &.id ql qr);
hits := query.run (query.semi &.id &.id ql qr);
miss := query.run (query.anti &.id &.id ql qr);
groups := query.run (query.aggregate &.id &summ ql);
!^{
    ! print (== (:# join) (:# (*? &.id &.id lt rt)));
    ! print (== (:# hits) (:# (df.semi &.id &.id lt rt)));
    ! print (== (:# miss) (:# (df.anti &.id &.id lt rt)));
    ! print (== (:# groups) (:# (df.agg &.id &summ lt)));
};
"#,
    );
    for optimize in [true, false] {
        let output = run_with_options(
            &program,
            RuntimeOptions {
                optimize,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(output.stdout, "1b\n1b\n1b\n1b\n");
    }
}

#[test]
fn profile_materializes_once_with_same_work_in_both_modes() {
    let program = checked(
        r#"
<< "query";
t := #: .{ ok:=[1b 0b 1b]; x:=[1n 2n 3n]; };
q := query.filter &.ok (query.from t);
p := query.profile q;
!^{
    ! print (.rows p,.work p,.x (.table p));
    ! print (.plan p);
};
"#,
    );
    for optimize in [true, false] {
        let output = run_with_options(
            &program,
            RuntimeOptions {
                optimize,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(output.stdout, "(2, 5, [1 3])\nFilter <- Source\n");
    }
}

#[test]
fn whole_table_barriers_keep_window_alignment_and_empty_schema() {
    let program = checked(
        r#"
<< "query";
<< "df";
sample :: { group:s; x:z; };
t:#sample := #: [sample{group:="a"; x:=3z;}
                   sample{group:="b"; x:=2z;}
                   sample{group:="a"; x:=1z;}];
spans(t:#sample):[n] := df.rownum &.group &.x t;
wide(t:#sample) := df.select (\r -> .{ copy:=.x r; }) t;
p := query.from t;
wps := query.window &spans p;
wempty := query.window &spans (query.limit 0n p);
reshaped := query.reshape &wide p;
!^{
    ! print (.2 query.run wps,.2 query.run wempty,.copy query.run reshaped);
};
"#,
    );
    for optimize in [true, false] {
        let output = run_with_options(
            &program,
            RuntimeOptions {
                optimize,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(output.stdout, "([2 1 1], [], [3 2 1])\n");
    }
}

#[test]
fn whole_table_window_length_mismatch_is_deferred_to_the_stage() {
    let program = checked(
        r#"
<< "query";
t := #[ (1z,2z) (3z,4z) ];
wrong(t:#(z,z)):[n] := [1n];
pending := query.window &wrong (query.from t);
!^{ ! print (query.run pending); };
"#,
    );
    for optimize in [true, false] {
        let error = run_with_options(
            &program,
            RuntimeOptions {
                optimize,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(
            error.message,
            "R0001: query window length differs from input row count"
        );
    }
}
