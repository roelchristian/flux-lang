//! Local inference must follow lexical dependencies, not the order of bodies.
use super::{run_script, script};
use flux_lang::{
    infer, parser, resolve, semantic,
    types::{Class, Prim, Scheme, Type},
};

fn accepts(source: &str, expected: &str) {
    let fixture = script("local-dependencies", source);
    for (mode, stdout) in [
        (&["check"][..], ""),
        (&[][..], expected),
        (&["run-hir"][..], expected),
    ] {
        let output = run_script(&fixture, mode);
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{mode:?}: {}\n{source}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), stdout, "{source}");
    }
}

fn rejects(source: &str, code: &str, detail: &str) {
    let executable = format!("{source}\n! =>\n    ()");
    let fixture = script("local-dependencies-error", &executable);
    let mut first = None;
    for mode in [&["check"][..], &[][..], &["run-hir"][..]] {
        let output = run_script(&fixture, mode);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success()
                && output.stdout.is_empty()
                && stderr
                    .lines()
                    .next()
                    .is_some_and(|line| line.contains(code))
                && stderr.contains(detail),
            "{mode:?}: expected {code} / {detail:?}: {stderr}\n{source}",
        );
        if let Some(expected) = &first {
            assert_eq!(
                stderr.as_ref(),
                expected,
                "same compile diagnostic in {mode:?}"
            );
        } else {
            first = Some(stderr.into_owned());
        }
    }
}

fn schemes(source: &str, wanted: &[&str]) -> Vec<Scheme> {
    let program = flux_lang::parser::parse(source).expect("parse");
    let lexical = resolve::resolve(&program).expect("resolve");
    let inferred = infer::infer(&program, &lexical).expect("infer");
    wanted
        .iter()
        .map(|name| {
            let mut matches = inferred
                .bindings
                .iter()
                .filter(|(symbol, _)| lexical.symbol(**symbol).name == *name);
            let (_, scheme) = matches.next().expect("checked local binding scheme");
            assert!(matches.next().is_none(), "ambiguous test binding {name}");
            scheme.clone()
        })
        .collect()
}

// Compare alpha-equivalence by structural identity, not serial type IDs.
fn identity_scheme(scheme: &Scheme) {
    let Type::Fun(arg, output) = &scheme.ty else {
        panic!("expected an identity function: {scheme:?}");
    };
    let Type::Var(var) = **arg else {
        panic!("argument was specialized: {scheme:?}");
    };
    assert_eq!(arg, output);
    assert_eq!(scheme.vars, [var]);
    assert!(scheme.constraints.is_empty() && scheme.row_lacks.is_empty());
}

fn permutations(items: &mut [&str], at: usize, visit: &mut impl FnMut(&[&str])) {
    if at == items.len() {
        visit(items);
    } else {
        for i in at..items.len() {
            items.swap(at, i);
            permutations(items, at + 1, visit);
            items.swap(at, i);
        }
    }
}

#[test]
fn independent_direct_reference_and_tacit_uses_for_all_declaration_orders() {
    let mut templates = [
        "identity(x) := x",
        "direct(x) := identity x",
        "quoted(x) := @ &identity x",
        "composed/1 := &(@. identity .)",
    ];
    let mut orders = 0;
    permutations(&mut templates, 0, &mut |decls| {
        // Rotate the position of the eager initializer as well as permuting
        // the bodies. References to these capture-free callables are safe at
        // every location; the compiler must not choose an instantiation from
        // the first initializer operand.
        let cut = orders % (decls.len() + 1);
        let source = format!(
            "outer(u:()) := (=>\n    {}\n    value := (direct 1z, direct \"direct\", quoted 2z, quoted \"ref\", composed 3z, composed \"tacit\")\n    {}\n    value\n)\n!^ =>\n    ! print outer ()",
            decls[..cut].join("\n    "),
            decls[cut..].join("\n    ")
        );
        accepts(&source, "(1, direct, 2, ref, 3, tacit)\n");
        for scheme in schemes(&source, &["identity", "direct", "quoted", "composed"]) {
            identity_scheme(&scheme);
        }
        orders += 1;
    });
    assert_eq!(orders, 24);
}

#[test]
fn forward_rows_and_numeric_qualifiers_are_instantiated_per_use() {
    let source = r#"
outer(u:()) := (=>
    first := project .{ item := 8n, label := "one" }
    second := project .{ flag := 1b, item := "two" }
    natural := square 3n
    rational := @ &square 0.5q
    decimal := forward 1.20d
    forward/1:~a->~a | num ~a := (& =>
        @. square .
    )
    project(x) := .item x
    square(x:~a):~a | num ~a := * x x
    (first,second,natural,rational,decimal)
)
!^ =>
    ! print outer ()
"#;
    accepts(source, "(8, two, 9, 1/4, 1.4400)\n");
    let types = schemes(source, &["project", "forward", "square"]);
    let Type::Fun(input, output) = &types[0].ty else {
        panic!("expected checked projection signature");
    };
    let Type::Record(row) = input.as_ref() else {
        panic!("expected open row: {input:?}");
    };
    let tail = row.tail.expect("projection retains its open row");
    assert_eq!(row.fields, [("item".to_owned(), (**output).clone())]);
    assert!(types[0].vars.contains(&tail));
    assert!(types[0].row_lacks[&tail].contains("item"));
    for scheme in &types[1..] {
        assert!(scheme.constraints.iter().any(|c| c.class == Class::Num));
    }
}

#[test]
fn literal_defaults_and_expected_numeric_types_stay_local_to_each_call() {
    let source = r#"
outer(u:()) := (=>
    defaulted := ident 4
    exact:q := ident 4
    real:r := @ &ident 4
    fraction := ident 0.25
    ident(x) := x
    (defaulted,exact,real,fraction)
)
!^ =>
    ! print outer ()
"#;
    accepts(source, "(4, 4, 4, 1/4)\n");
    let actual = schemes(source, &["defaulted", "exact", "real", "fraction"]);
    for (scheme, expected) in actual.iter().zip([Prim::Z, Prim::Q, Prim::R, Prim::Q]) {
        assert_eq!(scheme.ty, Type::Prim(expected));
    }
}

#[test]
fn schedules_deferred_captures_without_changing_lexical_shadowing() {
    accepts(
        r#"
payload := "outside"
outer(u:()) := (=>
    saved := (& =>
        read
    )
    early(x) := (x,payload)
    before := early 5z
    via(x) := read x
    payload := 12z
    read(x) := (x,payload)
    (before,early "later",@ saved 7z,@ saved "text",via 9z,via "proxy")
)
!^ =>
    ! print outer ()
"#,
        "((5, outside), (later, outside), (7, 12), (text, 12), (9, 12), (proxy, 12))\n",
    );
}

#[test]
fn recursive_components_generalize_only_after_all_members_are_solved() {
    accepts(
        r#"
outer(u:()) := (=>
    before := (first 3n 7z,second 2n "still text")
    first(k,x) := (? =>
        = k 0n : x
        _ : second (- k 1n) x
    )
    second(k,x) := first k x
    before
)
!^ =>
    ! print outer ()
"#,
        "(7, still text)\n",
    );
    rejects(
        r#"outer(u:()) := (=>
    first(x) := second [x]
    second(y) := first y
    ()
)"#,
        "E0200",
        "occurs check",
    );
}

#[test]
fn suspended_function_value_and_callable_can_form_a_legal_mixed_component() {
    accepts(
        r#"
outer(u:()) := (=>
    saved := &walk
    walk(k,x) := (? =>
        = k 0n : x
        _ : @@ saved ((- k 1n),x)
    )
    (walk 2n 7z,walk 1n "text",@@ saved (3n,1b))
)
!^ =>
    ! print outer ()
"#,
        "(7, text, 1b)\n",
    );
    accepts(
        r#"
outer(u:()):z := (=>
    alias := &step
    step(k:n):z := (? =>
        = k 0n : 1z
        _ : @ alias (- k 1n)
    )
    step 1n
)
!^ =>
    ! print outer ()
"#,
        "1\n",
    );
}

#[test]
fn deferred_fallible_value_in_a_mixed_component_keeps_its_error_default() {
    accepts(
        r#"
outer(u:()) := (=>
    pending := (!^ =>
        read ()
    )
    read(v:()) := (=>
        saved := pending
        4z
    )
    pending
)
!^ =>
    value := (^= ! outer () =>
        _ : 9z
    )
    ! print value
"#,
        "4\n",
    );
}

#[test]
fn eager_reads_of_pending_values_and_forward_ordinary_names_are_not_legalized() {
    for source in [
        r#"outer(u:()) := (=>
    cap := read ()
    read(x:()) := cap
    cap
)"#,
        r#"outer(u:()) := (=>
    saved := (& =>
        read
    )
    cap := @ saved ()
    read(x:()) := cap
    cap
)"#,
        r#"outer(u:()) := (=>
    before := read ()
    cap := 12z
    read(x:()) := cap
    before
)"#,
    ] {
        rejects(source, "E0100", "before its initializer has finished");
    }

    rejects(
        r#"outer(u:()) := (=>
    read(x:()) := cap
    cap := 12z
    read ()
)"#,
        "unknown name",
        "`cap`",
    );
}

#[test]
fn expansive_and_capturing_bindings_are_not_accidentally_generalized() {
    rejects(
        r#"outer(u:()) := (=>
    weak := @ &ident &ident
    a := @ weak 1z
    b := @ weak "text"
    ident(x) := x
    (a,b)
)"#,
        "E0200",
        "cannot unify",
    );
    rejects(
        r#"outer(u:()) := (=>
    weak:~a->~a := @ &ident &ident
    ident(x) := x
    @ weak 1z
)"#,
        "E0200",
        "value restriction",
    );
    rejects(
        r#"outer(capture) := (=>
    use(x:~a):~a := capture
    use 1z
)"#,
        "E0200",
        "escapes",
    );
    // This initializer chooses an alias without invoking the callable, so
    // the mixed cycle is safe to construct. Its expansive value still
    // prevents both linked members from generalizing the shared variable.
    rejects(
        r#"outer(u:()) := (=>
    alias := ? 1b &walk &walk
    walk(k,x) := (? =>
        = k 0n : x
        _ : @@ alias ((- k 1n),x)
    )
    (walk 2n 7z,walk 1n "blocked")
)"#,
        "E0200",
        "cannot unify",
    );
}

#[test]
fn type_scheduling_does_not_change_which_effects_run_or_in_what_order() {
    accepts(
        r#"
!^ =>
    a := ^? ! (!^ =>
        ! print "first"
        4z
    )
    number := ident a
    ! print "between"
    b := ^? ! (!^ =>
        ! print "second"
        "payload"
    )
    text := ident b
    captured(x) := (x,a,b)
    ident(x) := x
    ! print (number,text,captured 7z)
"#,
        "first\nbetween\nsecond\n(4, payload, (7, 4, payload))\n",
    );
}

#[test]
fn named_statement_effect_binding_can_be_a_callable_capture_in_the_rust_ast() {
    use parser::{Expr, Stmt};
    // Source syntax uses named definitions for binding action results, but
    // Stmt::Effect also exposes a named form to public Rust AST consumers.
    let mut program = parser::parse(
        r#"
!^ =>
    saved := &read
    held := 12z
    read(x) := (x,held)
    ! print (@ saved 7z,@ saved "text")
"#,
    )
    .expect("parse");
    let Some(Expr::Action(_, Some(body))) = program.entry.as_mut() else {
        panic!("expected an action entry");
    };
    let Expr::FallibleActionBody(stmts, _) = body.as_mut() else {
        panic!("expected a combined action body");
    };
    let Stmt::Def {
        name, body, start, ..
    } = &stmts[1]
    else {
        panic!("expected a parsed value initializer");
    };
    stmts[1] = Stmt::Effect {
        name: Some(name.clone()),
        body: body.clone(),
        start: *start,
    };
    let checked = semantic::prepare(
        &program,
        semantic::Mode::Script,
        semantic::Policy::TypedOnly,
    )
    .expect("compile the programmatically named binding");
    assert_eq!(
        checked.run().expect("evaluate checked HIR").stdout,
        "((7, 12), (text, 12))\n"
    );
}

#[test]
fn equality_order_and_hash_constraints_survive_forward_polymorphic_uses() {
    let source = r#"
outer(u:()) := (=>
    goods := (
        equiv 4z 4z, equiv "a" "b",
        prior 4z 5z, prior "a" "b",
        classes [1z 1z 2z], classes ["a" "b"],
        @ &. 1z, @ &. "kept"
    )
    equiv(x,y) := == x y
    prior(x,y) := < x y
    classes(xs) := # (=: &. xs)
    goods
)
!^ =>
    ! print outer ()
"#;
    accepts(source, "(1b, 0b, 1b, 1b, 2, 2, 1, kept)\n");
    for (scheme, class) in schemes(source, &["equiv", "prior", "classes"])
        .into_iter()
        .zip([Class::Eq, Class::Ord, Class::Hash])
    {
        assert!(scheme.constraints.iter().any(|c| c.class == class));
    }
}
