use super::specialised_arrays::{equivalent, Outcome};

#[test]
fn partitioned_windows_scatter_to_input_order_and_rank_ties_stably() {
    equivalent(
        r#"
<< "df";
t := #: .{
    p := ["b" "a" "b" "a" "b" "a" "b" "a"];
    key := [?1 2z ?1 1z ?1 2z ?0 ?1 1z ?1 1z ?1 3z ?1 2z];
    value := [20q 10q 30q 99q 5q 40q 200q 100q];
};
!^{
    ! print (df.rownum &.p &.key t, df.rank &.p &.key t, df.denserank &.p &.key t);
    ! print (df.lag 1n &.p &.key &.value t, df.lead 1n &.p &.key &.value t);
    ! print (df.cumsum &.p &.key &.value t, df.rollmean 2n &.p &.key &.value t);
};
"#,
        Outcome::Ok(concat!(
            "([2 2 3 1 1 3 4 4], [2 2 2 1 1 2 4 4], [2 2 2 1 1 2 3 3])\n",
            "([?1 5 ?1 99 ?1 20 ?0 ?0 ?1 10 ?1 30 ?1 40], ",
            "[?1 30 ?1 40 ?1 200 ?1 10 ?1 20 ?1 100 ?0 ?0])\n",
            "([25 109 55 99 5 149 255 249], [?1 25/2 ?1 109/2 ?1 25 ?0 ?0 ?1 25 ?1 115 ?1 70])\n"
        )),
        &[],
    );
}

#[test]
fn nested_absence_and_hash_equivalent_partition_keys_are_not_flattened() {
    equivalent(
        r#"
<< "df";
t := #: .{
    p := [-0.0r 0r -0.0r 0r];
    key := [?1 (?1 2z) ?1 ?0 ?0 ?1 (?1 2z)];
    val := [?1 3z ?0 ?1 7z ?1 2z];
};
!^{
    ! print (df.rank &.p &.key t, df.denserank &.p &.key t);
    ! print df.lag 1n &.p &.key &.val t;
    ! print df.lead 0n &.p &.key &.val t;
    ! print df.lead 184467440737095516150n &.p &.key &.val t;
};
"#,
        Outcome::Ok(concat!(
            "([3 2 1 3], [3 2 1 3])\n",
            "[?1 ?0 ?1 ?1 7 ?0 ?1 ?1 3]\n",
            "[?1 ?1 3 ?1 ?0 ?1 ?1 7 ?1 ?1 2]\n",
            "[?0 ?0 ?0 ?0]\n"
        )),
        &[],
    );
}

#[test]
fn prefixes_distinguish_ordered_scalar_addition_from_statistical_accumulation() {
    equivalent(
        r#"
<< "df"
<< "stat"
exact := [1.20d 2.30d 1.00d]
real := [1e16r 1r -1e16r]
t := #: .{
    idx := [3z 1z 2z],
    exact := [1.00d 1.20d 2.30d],
    real := [-1e16r 1e16r 1r]
}
group(row) := ()
exact_prefixes : [q] := stat.cumsum exact
real_prefixes : [r] := stat.cumsum real
decimal_window : [d] := df.cumsum &group &.idx &.exact t
real_window : [r] := df.cumsum &group &.idx &.real t
empty_stats : [q] := stat.cumsum ([: 0n exact)
empty_window : [d] := df.cumsum &group &.idx &.exact ([: 0n t)
!^ =>
    ! print df.rollmean 2n &group &.idx &.exact t
    ! print (exact_prefixes, decimal_window)
    ! print (real_prefixes, real_window)
    ! print df.rollmean 2n &group &.idx &.real t
    ! print (empty_stats, empty_window)
"#,
        Outcome::Ok(concat!(
            "[?1 33/20 ?0 ?1 7/4]\n",
            "([6/5 7/2 9/2], [4.50 1.20 3.50])\n",
            "([10000000000000000 10000000000000000 1], [0 10000000000000000 10000000000000000])\n",
            "[?1 -5000000000000000 ?0 ?1 5000000000000000]\n",
            "([], [])\n"
        )),
        &[],
    );
}

#[test]
fn typed_empty_results_and_reshaped_rows_keep_the_checked_schema() {
    equivalent(
        r#"
<< "df";
t := #[ ("a",[1z 2z]) ("b",[3z]) ];
z := [: 0n t;
xs:#((s,[z]),z) := df.explode &.2 t;
empty:#((s,[z]),z) := df.explode &.2 z;
pick(x:(s,[z])) := [("west", # .2 x) ("east", # .2 x)];
ys:#((s,[z]),s,n) := df.unpivot &pick t;
emptyu:#((s,[z]),s,n) := df.unpivot &pick z;
grp(x) := ();
ranked:[n] := df.rank &grp &.1 z;
!^{
    ! print (xs,ys);
    ! print (empty,emptyu,ranked);
};
"#,
        Outcome::Ok(concat!(
            "(#[((a, [1 2]), 1) ((a, [1 2]), 2) ((b, [3]), 3)], ",
            "#[((a, [1 2]), west, 2) ((a, [1 2]), east, 2) ((b, [3]), west, 1) ((b, [3]), east, 1)])\n",
            "(#[], #[], [])\n"
        )),
        &[],
    );
}

#[test]
fn pivot_uses_first_seen_groups_labels_and_decimal_key_equality() {
    equivalent(
        r#"
<< "df";
t := #[ (2.00d,"right",7z) (1.200d,"third",4z) (2.0d,"left",13z) (1.2d,"right",9z) ];
p:#.{key:d; cells:{s:z};} := df.pivot &.1 &.2 &.3 t;
empty:#.{key:d; cells:{s:z};} := df.pivot &.1 &.2 &.3 ([: 0n t);
first := ?! .: 1n (:# p);
!^{
    ! print p;
    ! print empty;
    ! print (.: "right" .cells first, .: "missing" .cells first);
};
"#,
        Outcome::Ok(concat!(
            "#[{key := 2.00; cells := #{right : 7; left : 13}} ",
            "{key := 1.200; cells := #{third : 4; right : 9}}]\n",
            "#[]\n",
            "(?1 7, ?0)\n"
        )),
        &[],
    );
}

#[test]
fn window_callback_order_follows_source_rows_not_sorted_rows() {
    equivalent(
        r#"
<< "df";
t := #[ (2z,0z) (1z,1z) ];
p(x:(z,z)):z := ?{ = .1 x 1z : // 1z 0z; _ : 0z; };
s(x:(z,z)):z := .1 x;
v(x:(z,z)):z := ?! ?0;
!^{
    ! print "before";
    ! print df.cumsum &p &s &v t;
    ! print "unreachable";
};
"#,
        Outcome::Fault {
            stdout: "before\n",
            diagnostic: &["R0001", "unwrap", "test.flx:6:"],
        },
        &[],
    );
}

#[test]
fn interval_and_reshape_limits_reject_before_more_rows_are_dispatched() {
    equivalent(
        r#"
<< "df";
t := #[ ("s","left",1z) ("s","left",2z) ];
!^{ ! print df.pivot &.1 &.2 &.3 t; };
"#,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["R0001", "duplicate row/column key", "test.flx:4:"],
        },
        &[],
    );
    equivalent(
        r#"
<< "df";
zero:#(z,z) := #[];
group(x) := ();
!^{ ! print df.rollmean 0n &group &.1 &.2 zero; };
"#,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["R0001", "rolling window must be positive"],
        },
        &[],
    );
    equivalent(
        r#"
<< "df";
t := #[ ("first",[1z 2z 3z]) ("second",[4z 5z 6z]) ];
!^{ ! print df.explode &.2 t; };
"#,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["R0001", "reshaped table exceeds the row limit"],
        },
        &[("FLUX_MAX_ELEMENTS", "5")],
    );
}

#[test]
fn window_references_use_checked_types_for_mixed_inline_and_wide_exact_order() {
    equivalent(
        r#"
<< "df";
big := 340282366920938463463374607431768211456z;
samples := #[ (big,1z) (-: big,3z) (5z,2z) ];
grp(x) := ();
ranker:((z,z)->())->((z,z)->z)->#(z,z)->[n] := &df.rank;
lagger:n->((z,z)->())->((z,z)->z)->((z,z)->z)->#(z,z)->[?z] := &df.lag;
!^{
    ! print @@ ranker (&grp,&.1,samples);
    ! print @@ lagger (1n,&grp,&.1,&.2,samples);
    ! print df.cumsum &grp &.2 &.1 samples;
};
"#,
        Outcome::Ok(concat!(
            "[3 1 2]\n",
            "[?1 2 ?0 ?1 3]\n",
            "[340282366920938463463374607431768211456 5 340282366920938463463374607431768211461]\n"
        )),
        &[],
    );
}

#[test]
fn open_rows_and_polymorphic_optional_order_use_checked_call_sites() {
    equivalent(
        r#"
<< "df";
ranks(t:#.{part:s; key:?z; | ~r}):[n] := df.rank &.part &.key t;
window(p:~r->~k,o:~r->?~o,t:#~r):[n] | hash ~k, ord ~o := df.rank p o t;
a := #: .{part:=["x" "x"]; key:=[?1 2z ?0]; extra:=[1b 0b];};
!^{ ! print (ranks a, window &.part &.key a); };
"#,
        Outcome::Ok("([2 1], [2 1])\n"),
        &[],
    );
}
