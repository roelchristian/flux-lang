//! Small source and substitution graphs must be admitted before owned type
//! expansion, while independent ordinary definitions remain unrestricted.
use super::{run_script, script};
use crate::support::{flux, piped_output};
use flux_lang::{
    diagnostic::Category,
    types::{Class, Constraint, ConstructorHead, InferCtx, Prim, Row, Scheme, Type},
    Error, PathError,
};

const COMPLEXITY: &str = "compiler type complexity limit exceeded";

fn assert_complexity(message: &str) {
    assert!(message.contains(COMPLEXITY), "{message}");
    // A diagnostic must describe the admission failure without printing the
    // expanded type that the admission pass was intended to avoid allocating.
    assert!(message.len() < 8_192, "oversized complexity diagnostic");
}

fn assert_type_complexity(error: &Error) {
    assert_eq!(
        error.structured().expect("structured type error").category,
        Category::Type
    );
    assert_complexity(&error.message);
}

fn tuple_expansion_source() -> String {
    // The original 304-byte audit reproducer: eighteen aliases suffice to
    // describe an exponentially larger owned type tree.
    let mut source = String::from("x0 := 1z\n");
    for index in 1..=18 {
        source.push_str(&format!("x{index} := (x{0}, x{0})\n", index - 1));
    }
    source
}

fn substitution_graph() -> (InferCtx, Type) {
    let mut cx = InferCtx::new();
    let variables: Vec<_> = (0..=18).map(|_| cx.fresh()).collect();
    // Bind parents before their children so the context retains the compact
    // substitution graph instead of constructing the expanded tree in the test.
    for pair in variables.windows(2) {
        cx.unify(&pair[0], &Type::Tuple(vec![pair[1].clone(); 2]))
            .unwrap();
    }
    (cx, variables[0].clone())
}

fn deep_type() -> Type {
    (0..192).fold(Type::Prim(Prim::Z), |inner, _| Type::Seq(Box::new(inner)))
}

#[test]
fn original_tuple_expansion_is_a_bounded_type_error_in_source_frontends() {
    let source = tuple_expansion_source();
    assert_type_complexity(&flux_lang::check_source(&source).unwrap_err());
    assert_type_complexity(&flux_lang::run_source(&source).unwrap_err());
}

#[test]
fn aggregate_types_are_admitted_while_children_are_collected() {
    let mut prefix = String::from("x0 := 1z\n");
    for index in 1..=13 {
        prefix.push_str(&format!("x{index} := (x{0}, x{0})\n", index - 1));
    }
    // Each x13 is legal in isolation. Waiting for the whole aggregate would
    // allocate about a million nodes and reach the later ordinary type error
    // before its oversized container was ever checked.
    let mut tuple = prefix.clone() + "wide := (";
    let mut record = prefix + "wide := .{ ";
    for index in 0..64 {
        tuple.push_str("x13, ");
        record.push_str(&format!("field{index} := x13, "));
    }
    tuple.push_str("+ 1b 1b)\n");
    record.push_str("last := + 1b 1b }\n");
    for source in [tuple, record] {
        assert_type_complexity(&flux_lang::check_source(&source).unwrap_err());
    }
}

#[test]
fn flat_parameter_lists_are_admitted_before_curried_type_construction() {
    let params = (0..4_096)
        .map(|index| format!("arg{index}"))
        .collect::<Vec<_>>()
        .join(",");
    // The later body error must not hide the unbounded arrow chain that
    // collecting a flat source parameter list would otherwise create first.
    let source = format!("wide({params}) := + 1b 1b\n");
    assert_type_complexity(&flux_lang::check_source(&source).unwrap_err());
}

#[test]
fn original_tuple_expansion_is_rejected_by_paths_and_cli_before_execution() {
    let source = tuple_expansion_source() + "! =>\n    ! print \"unreachable\"\n";
    let fixture = script("type-complexity", &source);
    match flux_lang::check_path(fixture.join("test.flx")).unwrap_err() {
        PathError::Semantic { error, rendered } => {
            assert_type_complexity(&error);
            assert_complexity(&rendered);
            assert!(rendered.contains("test.flx:"), "{rendered}");
        }
        other => panic!("expected semantic admission error: {other}"),
    }
    for mode in ["check", "run-hir"] {
        let output = run_script(&fixture, &[mode]);
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(!output.status.success(), "{mode} unexpectedly succeeded");
        assert!(output.stdout.is_empty());
        assert!(stderr.contains("E0200"), "{stderr}");
        assert_complexity(&stderr);
    }
}

#[test]
fn rejected_repl_load_is_atomic_and_the_next_compilation_can_succeed() {
    let fixture = script("type-complexity-repl", &tuple_expansion_source());
    let transcript = format!(
        ":load \"{}\"\nx0\n+ 2z 3z\n:quit\n",
        fixture.join("test.flx").display()
    );
    let output = piped_output(&mut flux(), transcript.as_bytes());
    let stderr = String::from_utf8(output.stderr).unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{stderr}");
    assert_complexity(&stderr);
    assert!(
        stderr.contains("unknown name") && stderr.contains("x0"),
        "{stderr}"
    );
    assert_eq!(stdout, "5 : z\n");
}

#[test]
fn checked_context_operations_reject_compact_substitution_expansion() {
    let (cx, root) = substitution_graph();
    assert_complexity(&cx.try_resolve(&root).unwrap_err());

    let (cx, root) = substitution_graph();
    assert_complexity(&cx.try_free_vars(&root).unwrap_err());

    let (cx, root) = substitution_graph();
    assert_complexity(&cx.try_generalize(&root, &[], &[]).unwrap_err());

    let (cx, root) = substitution_graph();
    assert_complexity(
        &cx.try_generalize(&Type::Prim(Prim::Z), &[Scheme::mono(root)], &[])
            .unwrap_err(),
    );

    let (cx, root) = substitution_graph();
    let constraint = Constraint {
        class: Class::Eq,
        ty: root,
    };
    assert_complexity(
        &cx.try_generalize(&Type::Prim(Prim::Z), &[], &[constraint])
            .unwrap_err(),
    );

    let (cx, root) = substitution_graph();
    assert_complexity(
        &cx.try_rigid_escapes(&[99_999], &[Scheme::mono(root)])
            .unwrap_err(),
    );
}

#[test]
fn checked_context_operations_preserve_ordinary_polymorphic_schemes() {
    let mut cx = InferCtx::new();
    let variable = cx.fresh();
    let identity = Type::Fun(Box::new(variable.clone()), Box::new(variable.clone()));
    let scheme = cx.try_generalize(&identity, &[], &[]).unwrap();
    assert_eq!(scheme, cx.generalize(&identity, &[], &[]));
    assert_eq!(
        cx.try_free_vars(&identity).unwrap(),
        cx.free_vars(&identity)
    );

    let (integers, integer_constraints) = cx.try_instantiate(&scheme).unwrap();
    let (strings, string_constraints) = cx.try_instantiate(&scheme).unwrap();
    assert!(integer_constraints.is_empty() && string_constraints.is_empty());
    assert_ne!(integers, strings);
    for (instance, primitive) in [(&integers, Prim::Z), (&strings, Prim::S)] {
        let expected = Type::Fun(
            Box::new(Type::Prim(primitive)),
            Box::new(Type::Prim(primitive)),
        );
        cx.unify(instance, &expected).unwrap();
        assert_eq!(cx.try_resolve(instance).unwrap(), expected);
        assert!(cx.try_free_vars(instance).unwrap().is_empty());
    }
    let Type::Var(id) = variable else {
        unreachable!()
    };
    assert!(!cx.try_rigid_escapes(&[id], &[scheme]).unwrap());
    assert!(cx.complexity_error().is_none());
}

#[test]
fn checked_scheme_copies_admit_type_and_constraint_trees() {
    let mut cx = InferCtx::new();
    assert_complexity(&cx.try_instantiate(&Scheme::mono(deep_type())).unwrap_err());

    let mut cx = InferCtx::new();
    let mut scheme = Scheme::mono(Type::Prim(Prim::Z));
    scheme.constraints.push(Constraint {
        class: Class::Eq,
        ty: deep_type(),
    });
    assert_complexity(&cx.try_instantiate(&scheme).unwrap_err());

    let mut cx = InferCtx::new();
    let variable = cx.fresh();
    let wide = Type::Tuple(vec![Type::Prim(Prim::Z); 32_768]);
    assert_complexity(&cx.unify(&variable, &wide).unwrap_err());
}

#[test]
fn row_tail_expansion_is_checked_before_resolution() {
    let mut cx = InferCtx::new();
    let tails: Vec<_> = (0..=160).map(|_| cx.fresh_row()).collect();
    for (index, pair) in tails.windows(2).enumerate() {
        cx.unify(
            &Type::Record(Row {
                fields: vec![],
                tail: Some(pair[0]),
            }),
            &Type::Record(Row {
                fields: vec![(format!("field{index}"), Type::Prim(Prim::Z))],
                tail: Some(pair[1]),
            }),
        )
        .unwrap();
    }
    assert_complexity(
        &cx.try_resolve(&Type::Record(Row {
            fields: vec![],
            tail: Some(tails[0]),
        }))
        .unwrap_err(),
    );
}

#[test]
fn fixed_constructor_arguments_participate_in_expansion_admission() {
    for action in [false, true] {
        let (cx, root) = substitution_graph();
        let head = if action {
            ConstructorHead::ActRes(Box::new(root))
        } else {
            ConstructorHead::Result(Box::new(root))
        };
        assert_complexity(
            &cx.try_resolve(&Type::Constructor(Box::new(head)))
                .unwrap_err(),
        );
    }
}

#[test]
fn substituted_constructor_heads_are_checked_before_application() {
    for action in [false, true] {
        let mut cx = InferCtx::new();
        let variables: Vec<_> = (0..=18).map(|_| cx.fresh()).collect();
        let head_id = 1_000;
        let fixed = Box::new(variables[0].clone());
        let head = if action {
            ConstructorHead::ActRes(fixed)
        } else {
            ConstructorHead::Result(fixed)
        };
        // Bind the constructor before its fixed argument acquires the compact
        // expansion graph; head substitution must participate in admission too.
        cx.unify(
            &Type::Constructor(Box::new(ConstructorHead::Var(head_id))),
            &Type::Constructor(Box::new(head)),
        )
        .unwrap();
        for pair in variables.windows(2) {
            cx.unify(&pair[0], &Type::Tuple(vec![pair[1].clone(); 2]))
                .unwrap();
        }
        assert_complexity(
            &cx.try_resolve(&Type::ApplyCtor(head_id, Box::new(Type::Prim(Prim::Unit))))
                .unwrap_err(),
        );
    }
}

#[test]
fn admission_failure_survives_speculative_clones_and_unification_rollback() {
    let (mut cx, root) = substitution_graph();
    let speculative = cx.clone();
    let error = cx.unify(&root, &Type::Prim(Prim::Z)).unwrap_err();
    assert_complexity(&error);
    assert_eq!(cx.complexity_error().as_deref(), Some(error.as_str()));
    assert_eq!(
        speculative.complexity_error().as_deref(),
        Some(error.as_str())
    );
    assert_eq!(cx.try_resolve(&Type::Prim(Prim::Z)).unwrap_err(), error);
}

#[test]
fn nominal_template_duplication_is_admitted_before_field_substitution() {
    // Both the template and the actual tuple are modest on their own; expanding
    // every field with the actual type is the expensive operation.
    let mut source = String::from("wide[~a] ::\n");
    for index in 0..144 {
        source.push_str(&format!("    field{index} : ~a\n"));
    }
    let actual = std::iter::repeat("z")
        .take(144)
        .collect::<Vec<_>>()
        .join(",");
    source.push_str(&format!("read(x:wide[({actual})]) := .field0 x\n"));
    assert_type_complexity(&flux_lang::check_source(&source).unwrap_err());
}

#[test]
fn ordinary_polymorphism_nominals_and_open_rows_still_check_and_run() {
    let source = r#"
box[~a] ::
    item : ~a
identity(x:~a):~a := x
unwrap(x:box[~a]):~a := .item x
get(x:.{ value:~a, | ~r }):~a := .value x
! =>
    ! print (identity 7z, identity "text", unwrap (box { item := 9z }), get .{ value := "row", extra := 1z })
"#;
    flux_lang::check_source(source).unwrap();
    let output = run_script(&script("ordinary-type-admission", source), &["run-hir"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "(7, text, 9, row)\n"
    );
}

#[test]
fn independent_polymorphic_types_do_not_share_an_admission_budget() {
    const DEFINITIONS: usize = 64;
    const WIDTH: usize = 128;
    // Every function tree has 1 + 2 * (1 + WIDTH) = 259 nodes and depth two.
    // Together the independent trees exceed the 16,384-node per-type ceiling.
    // A compilation-wide quota therefore rejects this otherwise modest family.
    let tuple = std::iter::repeat("~a")
        .take(WIDTH)
        .collect::<Vec<_>>()
        .join(",");
    let mut source = String::new();
    for index in 0..DEFINITIONS {
        source.push_str(&format!("identity{index}(x:({tuple})):({tuple}) := x\n"));
    }
    // Check both ends of the independent declaration family at different
    // scalar types, preserving polymorphic instantiation and lexical scoping.
    for (name, index, scalar, value) in [
        ("integers", 0, "z", "7z"),
        ("strings", DEFINITIONS - 1, "s", "\"ok\""),
    ] {
        let annotation = std::iter::repeat(scalar)
            .take(WIDTH)
            .collect::<Vec<_>>()
            .join(",");
        let values = std::iter::repeat(value)
            .take(WIDTH)
            .collect::<Vec<_>>()
            .join(",");
        source.push_str(&format!(
            "{name} : ({annotation}) := identity{index} ({values})\n"
        ));
    }
    flux_lang::check_source(&source).expect("each independent type has its own admission budget");
}

#[test]
#[ignore = "scale qualification: runs in extended and cross-platform candidate validation"]
fn many_independent_generic_definitions_do_not_share_a_cumulative_type_quota() {
    let mut source = String::new();
    for index in 0..2_048 {
        source.push_str(&format!("identity{index}(x:~a):~a := x\n"));
    }
    source.push_str("integer := identity0 7z\ntext := identity2047 \"ok\"\n");
    flux_lang::check_source(&source).unwrap();
}
