use super::specialised_arrays::{equivalent, Outcome};

#[test]
fn right_full_and_cross_preserve_authored_order_and_optional_keys() {
    equivalent(
        r#"
<< "df"; << "opt";
lrow :: { k:?d; tag:s; };
rrow :: { k:?d; tag:s; };
l:#lrow := #[
    lrow {k:=?1 1.20d; tag:="a";}
    lrow {k:=?0; tag:="missing";}
    lrow {k:=?1 1.2d; tag:="b";}
    lrow {k:=?1 3d; tag:="left";}
];
r:#rrow := #[
    rrow {k:=?1 1.200d; tag:="x";}
    rrow {k:=?1 2d; tag:="right";}
    rrow {k:=?0; tag:="none";}
    rrow {k:=?1 1.2d; tag:="y";}
];
lname(x:lrow):s := .tag x;
rname(x:rrow):s := .tag x;
showright(x:(?lrow,rrow)):(s,s) := (?? "_" (opt.map &lname .1 x), .tag .2 x);
showfull(x:(?lrow,?rrow)):(s,s) := (?? "_" (opt.map &lname .1 x), ?? "_" (opt.map &rname .2 x));
showcross(x:(lrow,rrow)):(s,s) := (.tag .1 x,.tag .2 x);
empty:#lrow := #[];
!^{
    ! print :# (df.select &showright (df.right &.k &.k l r));
    ! print :# (df.select &showfull (df.full &.k &.k l r));
    ! print :# (df.select &showcross (df.cross (df.take 2n l) (df.take 2n r)));
    ! print # (df.cross empty r);
    ! print :# (df.select &showfull (df.full &.k &.k empty r));
};
"#,
        Outcome::Ok(concat!(
            "[(a, x) (b, x) (_, right) (missing, none) (a, y) (b, y)]\n",
            "[(a, x) (a, y) (missing, none) (b, x) (b, y) (left, _) (_, right)]\n",
            "[(a, x) (a, right) (missing, x) (missing, right)]\n",
            "0\n",
            "[(_, x) (_, right) (_, none) (_, y)]\n",
        )),
        &[],
    );
}

#[test]
fn asof_uses_inclusive_tolerance_duplicate_edges_and_nearest_tie_backward() {
    equivalent(
        r#"
<< "df"; << "opt";
lrow :: { t:z; };
rrow :: { t:z; tag:s; };
l:#lrow := #[
    lrow {t:=0z;} lrow {t:=1z;} lrow {t:=2z;} lrow {t:=5z;}
    lrow {t:=6z;} lrow {t:=9z;} lrow {t:=10z;}
];
r:#rrow := #[
    rrow {t:=1z;tag:="a";}
    rrow {t:=1z;tag:="b";}
    rrow {t:=5z;tag:="c";}
    rrow {t:=7z;tag:="d";}
    rrow {t:=10z;tag:="e";}
];
name(x:rrow):s := .tag x;
show(x:(lrow,?rrow)):(z,s) := (.t .1 x,?? "_" (opt.map &name .2 x));
none:#rrow := #[];
!^{
    ! print :# (df.select &show (df.asof &.t &.t -1z (?1 1z) l r));
    ! print :# (df.select &show (df.asof &.t &.t 1z ?0 l r));
    ! print :# (df.select &show (df.asof &.t &.t 0z ?0 l r));
    ! print :# (df.select &show (df.asof &.t &.t 0z ?0 l none));
};
"#,
        Outcome::Ok(concat!(
            "[(0, _) (1, b) (2, b) (5, c) (6, c) (9, _) (10, e)]\n",
            "[(0, a) (1, a) (2, c) (5, c) (6, d) (9, e) (10, e)]\n",
            "[(0, a) (1, b) (2, b) (5, c) (6, c) (9, e) (10, e)]\n",
            "[(0, _) (1, _) (2, _) (5, _) (6, _) (9, _) (10, _)]\n",
        )),
        &[],
    );
}

#[test]
fn asof_real_threshold_is_exact_and_nonfinite_distances_do_not_wrap() {
    equivalent(
        r#"
<< "df";
ones := #: .{ t := [1r]; };
minus := #: .{ t := [-1e-100r]; };
plus := #: .{ t := [1e-100r]; };
extreme := #: .{ t := [1e308r]; };
other := #: .{ t := [-1e308r]; };
!^{
    ! print (
        @: &?+ (.2 (df.asof &.t &.t -1z (?1 1r) ones minus)),
        @: &?+ (.2 (df.asof &.t &.t -1z (?1 1r) ones plus)),
        @: &?+ (.2 (df.asof &.t &.t -1z (?1 1e308r) extreme other))
    );
};
"#,
        Outcome::Ok("([0b], [1b], [0b])\n"),
        &[],
    );
}

#[test]
fn asof_real_nearest_distinguishes_rounded_ties() {
    equivalent(
        r#"
<< "df"; << "opt";
row :: { t:r; };
l:#row := #[row {t:=0r;} row {t:=1e-100r;}];
r:#row := #[row {t:=-1r;} row {t:=1r;}];
time(x:row):r := .t x;
hit(x:?row):?r := opt.map &time x;
!^{ ! print (@: &hit (.2 (df.asof &.t &.t 0z ?0 l r))); };
"#,
        Outcome::Ok("[?1 -1 ?1 1]\n"),
        &[],
    );
}

#[test]
fn extended_key_callbacks_evaluate_right_before_left() {
    for operation in [
        "df.right &lf &rf",
        "df.full &lf &rf",
        "df.asof &lf &rf 0z ?0",
    ] {
        equivalent(
            &format!(
                r#"
<< "df";
l := #: .{{ t := [0z]; }};
r := #: .{{ t := [0z]; }};
none:?z := ?0;
lf(x:.{{t:z;}}):z := // 1z .t x;
rf(x:.{{t:z;}}):z := ?! none;
!^{{ ! print "before"; ! print # ({operation} l r); }};
"#
            ),
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &["cannot unwrap ?0"],
            },
            &[],
        );
    }
}

#[test]
fn asof_exact_decimals_keep_scale_and_wide_differences_dont_overflow() {
    equivalent(
        r#"
<< "df"; << "opt";
reading :: { t:d; };
rrow :: { t:d; };
l:#reading := #[reading {t:=1.20d;} reading {t:=3.00d;}];
r:#rrow := #[rrow {t:=1.10d;} rrow {t:=1.300d;} rrow {t:=3.200d;}];
pick(x:rrow):d := .t x;
d := #: .{ t := [999999999999999999999999999999999999999999999999999999999996z]; };
w := #: .{ t := [
    999999999999999999999999999999999999999999999999999999999994z
    999999999999999999999999999999999999999999999999999999999997z
]; };
!^{
    ! print (@: (\x -> opt.map &pick x) (.2 (df.asof &.t &.t 0z (?1 0.10d) l r)));
    ! print (@: (\x -> ?+ x) (.2 (df.asof &.t &.t 0z (?1 1z) d w)));
};
"#,
        Outcome::Ok("[?1 1.10 ?0]\n[1b]\n"),
        &[],
    );
}

#[test]
fn cross_row_limit_and_asof_sortedness_errors_are_deterministic() {
    equivalent(
        r#"
<< "df";
l := #: .{ t := [1z 2z 3z 4z]; };
r := #: .{ t := [1z 2z 3z 4z]; };
!^{ ! print "before"; ! print # (df.cross l r); };
"#,
        Outcome::Fault {
            stdout: "before\n",
            diagnostic: &["cross join output row limit exceeded"],
        },
        &[("FLUX_MAX_ELEMENTS", "6")],
    );
    for (l, r, error) in [
        ("[2z 1z]", "[1z 2z]", "as-of left keys must be sorted"),
        ("[2z 1z]", "[2z 1z]", "as-of right keys must be sorted"),
    ] {
        equivalent(
            &format!(
                r#"
<< "df";
l := #: .{{ t := {l}; }};
r := #: .{{ t := {r}; }};
!^{{ ! print "before"; ! print # (df.asof &.t &.t 0z ?0 l r); }};
"#
            ),
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &[error],
            },
            &[],
        );
    }
}

#[test]
fn extended_joins_are_first_class_under_an_import_alias() {
    equivalent(
        r#"
<< "df" : frame;
lo := #: .{ t:=[1z 3z]; };
hi := #: .{ t:=[2z 3z]; };
!^{
    ! print (# (@@ &frame.cross (lo,hi)), # (@@ &frame.right (&.t,&.t,lo,hi)));
    ! print (# (@@ &frame.full (&.t,&.t,lo,hi)), # (@@ &frame.asof (&.t,&.t,0z,?0,lo,hi)));
};
"#,
        Outcome::Ok("(4, 2)\n(3, 2)\n"),
        &[],
    );
}

#[test]
fn malformed_asof_control_operands_are_rejected() {
    for (args, error) in [
        ("2z ?0", "as-of direction must be"),
        ("0z (?1 -1d)", "as-of tolerance must be nonnegative"),
    ] {
        equivalent(
            &format!(
                r#"
<< "df";
xs := #: .{{ t := [1.00d 2.50d]; }};
!^{{ ! print # (df.asof &.t &.t {args} xs xs); }};
"#
            ),
            Outcome::Fault {
                stdout: "",
                diagnostic: &[error],
            },
            &[],
        );
    }
}

#[test]
fn established_pair_joins_admit_duplicate_output_under_the_memory_budget() {
    for op in ["*=", "*?"] {
        let source = format!(
            r#"
i := .. 1z 257z;
l := #: .{{ key := * i 0z; id := i; }};
r := #: .{{ key := * i 0z; id := i; }};
!^{{ ! print "before"; ! print # ({op} &.key &.key l r); }};
"#,
        );
        equivalent(
            &source,
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &["tracked runtime memory limit exceeded"],
            },
            &[("FLUX_MAX_MEMORY", "1048576")],
        );
        equivalent(&source, Outcome::Ok("before\n66049\n"), &[]);
    }
}
