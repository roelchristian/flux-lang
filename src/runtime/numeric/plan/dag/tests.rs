use super::{execute, kernel, proof::Candidate, Attempt};
use crate::{
    hir::{CoreOp, ExprId, ExprKind, HirProgram, Span, Target},
    hir_eval::{array::Dense, repr, run_with_options, ResourcePolicy, RuntimeOptions, V},
    resolve::SymbolId,
};
use std::collections::HashMap;

fn program(source: &str) -> HirProgram {
    let syntax = crate::parser::parse_historical(source).unwrap();
    crate::semantic::prepare(
        &syntax,
        crate::semantic::Mode::Script,
        crate::semantic::Policy::TypedOnly,
    )
    .unwrap()
    .hir()
    .unwrap()
    .clone()
}

fn root(p: &HirProgram, op: CoreOp) -> ExprId {
    ExprId(
        p.arena
            .iter()
            .rposition(|n| matches!(n.kind, ExprKind::Call(Target::Builtin(x), _) if x == op))
            .expect("root operation"),
    )
}

fn packed(shape: &[usize], numbers: &[f64]) -> V {
    Dense::pack(
        shape.into(),
        numbers.iter().map(|x| V::Real(*x)).collect(),
        Span::default(),
    )
    .map_err(|e| e.into_error())
    .unwrap()
}

fn loaded(p: &HirProgram, a: V, b: V) -> HashMap<SymbolId, V> {
    p.groups
        .iter()
        .flatten()
        .zip([a, b])
        .map(|(d, v)| (d.symbol, v))
        .collect()
}

#[test]
fn verifier_preserves_occurrences_order_source_mappings_and_memory_admission() {
    let p = program(
        r#"
        a := form [2n 2n] [1r 2r 3r 4r];
        b := form [1n 2n] [10r 20r];
        x := -: (+ a b);
    "#,
    );
    let root = root(&p, CoreOp::Negate);
    let values = loaded(
        &p,
        packed(&[2, 2], &[1.0, 2.0, 3.0, 4.0]),
        packed(&[1, 2], &[10.0, 20.0]),
    );
    let lookup = |symbol| values.get(&symbol);
    let plan = Candidate::new(&p, root, lookup).expect("lower rights and lefts");
    let checked = plan
        .validate(&p, root, 13, 1, 3, lookup)
        .expect("prove candidate");
    assert_eq!(checked.fuel, 0);
    assert!(plan.validate(&p, root, 12, 1, 3, lookup).is_none());
    assert!(plan.validate(&p, root, 13, 1, 2, lookup).is_none());
    assert!(matches!(
        execute::run(&plan, &checked, p.node(root).span),
        Attempt::Done(Ok(v)) if repr(&v) == "array [2 2] [-11 -22 -13 -24]"
    ));
    assert!(Candidate::new(&p, root, |_| None).is_none());

    let mut forgery = Candidate::new(&p, root, lookup).unwrap();
    let inner = forgery.slots[forgery.root].unwrap().children[0].unwrap();
    forgery.slots[inner].as_mut().unwrap().children.swap(0, 1);
    assert!(forgery.validate(&p, root, 1000, 1, 4, lookup).is_none());

    let mut forgery = Candidate::new(&p, root, lookup).unwrap();
    let left = forgery.slots[inner].unwrap().children[0].unwrap();
    let replacement = packed(&[2, 2], &[0.0; 4]);
    let V::Dense(replacement) = &replacement else {
        unreachable!()
    };
    forgery.slots[left].as_mut().unwrap().input = Some(super::proof::Input::Dense(replacement));
    assert!(forgery.validate(&p, root, 1000, 1, 4, lookup).is_none());

    let mut modified = p.clone();
    modified.arena[root.0].evidence = None;
    assert!(kernel::source(&modified, root).is_none());

    let policy = ResourcePolicy {
        max_memory: 8 * std::mem::size_of::<V>() - 1,
        ..ResourcePolicy::default()
    };
    let _scope = crate::hir_eval::resources::enter(RuntimeOptions {
        resources: policy,
        optimize: true,
    })
    .unwrap();
    assert!(plan.validate(&p, root, 1000, 1, 4, lookup).is_none());
}

#[test]
fn ordered_reduction_is_eligible_and_stays_left_associated() {
    let p = program(
        r#"
        a := form [1n 3n] [10000000000000000r -10000000000000000r 1r];
        b := form [3n] [0r 0r -0.0r];
        x := +/ (+ a b);
    "#,
    );
    let root = root(&p, CoreOp::Sum);
    let values = loaded(
        &p,
        packed(&[1, 3], &[1e16, -1e16, 1.0]),
        packed(&[3], &[0.0, 0.0, -0.0]),
    );
    let lookup = |symbol| values.get(&symbol);
    let plan = Candidate::new(&p, root, lookup).expect("last-axis reduction");
    let checked = plan
        .validate(&p, root, 13, 1, 3, lookup)
        .expect("charge each logical cell exactly once");
    assert_eq!(checked.fuel, 0);
    assert!(matches!(
        execute::run(&plan, &checked, p.node(root).span),
        Attempt::Done(Ok(v)) if repr(&v) == "array [1] [1]"
    ));
}

#[test]
fn narrower_intermediate_is_not_speculatively_repeated_and_empty_leaves_are_valid() {
    let source = |shape, xs| {
        format!(
            r#"
        a:array[r] := form {shape} {xs};
        b := form [2n 3n] [1r 2r 3r 4r 5r 6r];
        x := + (-: a) b;
    "#
        )
    };
    let p = program(&source("[2n 1n]", "[1r 2r]"));
    let id = root(&p, CoreOp::Add);
    let values = loaded(&p, packed(&[2, 1], &[1.0, 2.0]), packed(&[2, 3], &[0.0; 6]));
    let lookup = |symbol| values.get(&symbol);
    let plan = Candidate::new(&p, id, lookup).unwrap();
    assert!(plan.validate(&p, id, 1000, 1, 12, lookup).is_none());

    // Every stage is explicitly empty. The reduction still produces one
    // identity per row, even though empty inputs use generic backing.
    let p = program(
        r#"
        ys:[r] := [];
        a := form [2n 0n] ys;
        x := +/ (-: a);
    "#,
    );
    let a = packed(&[2, 0], &[]);
    let id = root(&p, CoreOp::Sum);
    let symbol = p
        .arena
        .iter()
        .find_map(|n| {
            if n.ty.array_element().is_some() {
                if let ExprKind::Load(symbol) = n.kind {
                    return Some(symbol);
                }
            }
            None
        })
        .unwrap();
    let lookup = |id| (id == symbol).then_some(&a);
    let plan = Candidate::new(&p, id, lookup).unwrap();
    let checked = plan.validate(&p, id, 1000, 1, 10, lookup).unwrap();
    assert!(matches!(
        execute::run(&plan, &checked, p.node(id).span),
        Attempt::Done(Ok(v)) if repr(&v) == "array [2] [0 0]"
    ));
}

fn cli(
    p: &HirProgram,
    resources: ResourcePolicy,
    optimize: bool,
) -> Result<String, (Span, String)> {
    run_with_options(
        p,
        RuntimeOptions {
            resources,
            optimize,
        },
    )
    .map(|output| output.stdout)
    .map_err(|e| (e.structured().unwrap().primary, e.message))
}

#[test]
fn mixed_dag_strided_rank_zero_and_bool_reduction_preserve_outputs_and_budgets() {
    let p = program(
        r#"
        a := |: (form [3n 2n] [-0.0r -1r 2r 3r 5r -1r]);
        b := form [1n 3n] [0r 1r 2r];
        c := form [] [-0.0r];
        !^{
            ! print (-: (+ a b));
            ! print (+/ (- (* a b) c));
            ! print (&&/ (&& (>= a b) (~ (< a c))));
        };
    "#,
    );
    let default = ResourcePolicy::default();
    let expected = cli(&p, default, false).unwrap();
    assert_eq!(cli(&p, default, true).unwrap(), expected);
    for max_work in 1..150 {
        let limits = ResourcePolicy {
            max_work,
            ..default
        };
        assert_eq!(
            cli(&p, limits, true),
            cli(&p, limits, false),
            "work {max_work}"
        );
    }
    for max_depth in 1..15 {
        let limits = ResourcePolicy {
            max_depth,
            ..default
        };
        assert_eq!(
            cli(&p, limits, true),
            cli(&p, limits, false),
            "depth {max_depth}"
        );
    }
}

#[test]
fn speculative_lane_failure_reports_the_earlier_source_operation() {
    let p = program(
        r#"
        a := form [2n] [1r 1.7976931348623157e308r];
        b := form [2n] [1.7976931348623157e308r 1.7976931348623157e308r];
        c := form [2n] [0r 1r];
        !^{ ! print (+ (+ a b) (/ b c)); };
    "#,
    );
    let id = root(&p, CoreOp::Add);
    let values: HashMap<_, _> = p
        .groups
        .iter()
        .flatten()
        .zip([
            packed(&[2], &[1.0, f64::MAX]),
            packed(&[2], &[f64::MAX; 2]),
            packed(&[2], &[0.0, 1.0]),
        ])
        .map(|(d, v)| (d.symbol, v))
        .collect();
    let lookup = |symbol| values.get(&symbol);
    let plan = Candidate::new(&p, id, lookup).unwrap();
    let checked = plan.validate(&p, id, 1000, 1, 12, lookup).unwrap();
    assert!(matches!(
        execute::run(&plan, &checked, p.node(id).span),
        Attempt::Replay
    ));
    let generic = cli(&p, ResourcePolicy::default(), false).unwrap_err();
    assert_eq!(
        cli(&p, ResourcePolicy::default(), true).unwrap_err(),
        generic
    );
    assert!(generic.1.contains("nonfinite"), "{generic:?}");
    assert_ne!(generic.0, p.node(id).span);
}

#[test]
fn when_layout_or_leaf_is_unsupported_the_probe_has_no_effects() {
    let p = program(
        r#"
        a := form [2n] [1r 2r];
        leaf := !^{ ! print "once"; form [2n] [3r 4r] };
        !^{ ! print (-: (+ a (^? ! leaf))); };
    "#,
    );
    let output = cli(&p, ResourcePolicy::default(), true).unwrap();
    assert_eq!(output, "once\narray [2] [-4 -6]\n");
    assert_eq!(output, cli(&p, ResourcePolicy::default(), false).unwrap());
}

#[test]
fn packed_exact_to_real_admission_preserves_cast_bits_and_leaves_wide_values_ordinary() {
    use crate::hir_eval::{exact_i128, Domain};
    let p = program(
        r#"
        a := form [4n] [0z 9007199254740993z -9007199254740993z -9223372036854775808z];
        b := form [4n] [0n 1n 1n 18446744073709551615n];
        x := -: (+ (:r a) (:r b));
        !^{ ! print x; };
    "#,
    );
    let root = root(&p, CoreOp::Negate);
    let ints: [i64; 4] = [0, 9007199254740993, -9007199254740993, i64::MIN];
    let nats: [u64; 4] = [0, 1, 1, u64::MAX];
    let make = |xs: [i128; 4], domain| {
        Dense::pack(
            [4].as_slice().into(),
            xs.map(|n| exact_i128(n, domain)).into(),
            Span::default(),
        )
        .map_err(|e| e.into_error())
        .unwrap()
    };
    let values = loaded(
        &p,
        make(ints.map(i128::from), Domain::Integer),
        make(nats.map(i128::from), Domain::Natural),
    );
    let lookup = |symbol| values.get(&symbol);
    let plan = Candidate::new(&p, root, lookup).unwrap();
    let checked = plan.validate(&p, root, 1000, 1, 12, lookup).unwrap();
    let wanted = ints
        .into_iter()
        .zip(nats)
        .map(|(a, b)| (-(a as f64 + b as f64)).to_bits())
        .collect::<Vec<_>>();
    assert!(matches!(
        execute::run(&plan, &checked, p.node(root).span),
        Attempt::Done(Ok(V::Dense(dense)))
            if dense.real_slice().unwrap().iter().map(|x| x.to_bits()).eq(wanted)
    ));
    let defaults = ResourcePolicy::default();
    assert_eq!(cli(&p, defaults, true), cli(&p, defaults, false));

    let wide = loaded(
        &p,
        make([1i128 << 70, 1, 2, 3], Domain::Integer),
        make(nats.map(i128::from), Domain::Natural),
    );
    assert!(Candidate::new(&p, root, |symbol| wide.get(&symbol)).is_none());

    let _scope = crate::hir_eval::resources::enter(RuntimeOptions {
        resources: ResourcePolicy {
            max_exact_bits: 63,
            ..defaults
        },
        optimize: true,
    })
    .unwrap();
    assert!(Candidate::new(&p, root, lookup).is_none());
}

#[test]
fn tiles_preserve_strided_coordinates_and_rows_across_tile_boundaries() {
    let p = program(
        r#"
        a := |: (:r (form [66n 3n] (.. 1 198)));
        b := :r (form [1n 66n] (.. 1 66));
        !^{
            ! print (+/ (+ (-: a) b));
            ! print (||/ (&& (>= a b) (~ (> a 8r))));
        };
    "#,
    );
    let limits = ResourcePolicy::default();
    let ordinary = cli(&p, limits, false).unwrap();
    assert_eq!(
        ordinary,
        "array [3] [-4290 -4356 -4422]\narray [3] [1b 1b 1b]\n"
    );
    assert_eq!(cli(&p, limits, true).unwrap(), ordinary);
}

#[test]
fn callback_regions_authenticate_aliases_and_admit_the_full_reference_schedule() {
    use crate::{
        hir_eval::function,
        hir_eval::Function,
        types::{Prim, Type},
    };
    let p = program(
        r#"
        << "arr";
        a := form [2n 2n] [1r -2r 3r -4r];
        f:r -> r := &-:;
        value := arr.map &-: (@: f a);
    "#,
    );
    let root = root(&p, CoreOp::ArrayMap);
    let r = Type::Prim(Prim::R);
    let sig = Type::Fun(Box::new(r.clone()), Box::new(r));
    let input = packed(&[2, 2], &[1.0, -2.0, 3.0, -4.0]);
    let callback = function(Function::Core(CoreOp::Negate, sig.clone(), None));
    let values = loaded(&p, input, callback);
    let lookup = |symbol| values.get(&symbol);
    let plan = Candidate::new(&p, root, lookup).expect("two checked callbacks");
    let checked = plan.validate(&p, root, 24, 1, 3, lookup).unwrap();
    assert!(checked.callbacks);
    assert_eq!(checked.fuel, 0);
    assert!(plan.validate(&p, root, 23, 1, 3, lookup).is_none());
    assert!(plan.validate(&p, root, 24, 1, 2, lookup).is_none());
    assert!(matches!(
        execute::run(&plan, &checked, p.node(root).span),
        Attempt::Done(Ok(v)) if repr(&v) == "array [2 2] [1 -2 3 -4]"
    ));

    let replaced = function(Function::Core(CoreOp::MathExp, sig, None));
    let wrong = |symbol| {
        values.get(&symbol).map(|value| match value {
            V::Fun(_) => &replaced,
            _ => value,
        })
    };
    assert!(Candidate::new(&p, root, wrong).is_none());
    assert!(plan.validate(&p, root, 24, 1, 3, wrong).is_none());

    let mut forged = p.clone();
    let ExprKind::Call(_, ids) = &forged.node(root).kind else {
        unreachable!("mapped call")
    };
    let id = ids[0];
    forged.arena[id.0].kind = ExprKind::Reference(Target::Builtin(CoreOp::Abs));
    assert!(plan.validate(&forged, root, 24, 1, 3, lookup).is_none());
}

#[test]
fn functional_regions_preserve_limits_before_observable_partial_operations() {
    let p = program(
        r#"
        << "math";
        a := |: (form [2n 3n] [-0.0r 0r -2r 1e16r 1r -1e16r]);
        b := form [1n 3n] [0b 1b 0b];
        f:r -> r := &-:;
        x := @: f (@: &-: a);
        y := +/ (@: &-: x);
        z := &&/ (@: &~ b);
        !^{ ! print (x,y,z); };
    "#,
    );
    let policy = ResourcePolicy::default();
    assert_eq!(
        cli(&p, policy, true).unwrap(),
        "(array [3 2] [-0 10000000000000000 0 1 -2 -10000000000000000], array [3] [-10000000000000000 -1 10000000000000002], array [1] [0b])\n"
    );
    for work in 1..170 {
        let limits = ResourcePolicy {
            max_work: work,
            ..policy
        };
        assert_eq!(cli(&p, limits, true), cli(&p, limits, false), "work {work}");
    }
    for depth in 1..10 {
        let limits = ResourcePolicy {
            max_depth: depth,
            ..policy
        };
        assert_eq!(
            cli(&p, limits, true),
            cli(&p, limits, false),
            "depth {depth}"
        );
    }

    let partial = program(
        r#"
        << "math";
        a := form [1n 2n] [1.0e308r 1.0e308r];
        b := form [1n 2n] [1r 1r];
        !^{ ! print (+/ (@: &-: (/ a b))); };
    "#,
    );
    let want = cli(&partial, policy, false).unwrap_err();
    assert_eq!(cli(&partial, policy, true).unwrap_err(), want);
    assert!(want.1.contains("nonfinite"), "{want:?}");

    let faults = program(
        r#"
        << "math";
        a := form [1n 2n] [0r 1000r];
        !^{ ! print (@: &math.ln (@: &math.exp a)); };
    "#,
    );
    let want = cli(&faults, policy, false).unwrap_err();
    assert_eq!(cli(&faults, policy, true).unwrap_err(), want);
    assert!(want.1.contains("nonfinite"), "{want:?}");
}

#[test]
fn lone_fully_packed_map_reduce_keeps_the_fast_strided_reference() {
    let p = program(
        r#"
        a := form [2n 3n] [1r 2r 3r 4r 5r 6r];
        x := +/ (@: &-: a);
    "#,
    );
    let id = root(&p, CoreOp::Sum);
    let plain = packed(&[2, 3], &[1., 2., 3., 4., 5., 6.]);
    let V::Dense(matrix) = &plain else {
        unreachable!("matrix")
    };
    let strided = matrix
        .view(
            [2, 3].as_slice().into(),
            [1, 2].as_slice().into(),
            0,
            Span::default(),
        )
        .map_err(|control| control.into_error())
        .unwrap();
    for (input, eligible) in [(plain, true), (strided, false)] {
        let values = loaded(&p, input, V::Unit);
        let lookup = |symbol| values.get(&symbol);
        let plan = Candidate::new(&p, id, lookup).unwrap();
        assert_eq!(
            plan.validate(&p, id, 1000, 1, 10, lookup).is_some(),
            eligible
        );
    }
}
