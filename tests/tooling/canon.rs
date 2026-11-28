//! Executable contracts for the canonical grammar and public operator families.
use crate::support::{configure_execution, flux, script_command, script_output, TempDir};

fn check_and_run(source: &str, expected: &[u8]) {
    let fixture = TempDir::with_script("canon", "source.flx", source);
    let path = fixture.join("source.flx");
    let check = script_output(fixture.path(), ["check"], &path);
    assert!(check.status.success(), "{check:?}");

    for args in [&[][..], &["run-hir"][..]] {
        for generic in [false, true] {
            let mut command = script_command(fixture.path(), args, &path);
            configure_execution(&mut command, generic, &[]);
            let out = command.output().expect("invoke Flux");
            assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
            assert_eq!(out.stdout, expected);
        }
    }
}

#[test]
fn five_declaration_heads_keep_value_and_callable_arity_distinct() {
    check_and_run(
        r#"saved := add (sq 3z) 2z
row ::
    value : z

sq/1 : z -> z => * . .
add(x, y: z): z := + x y
first/1 : z -> z -> z := &+
through_value := &sq

!^ =>
    rowvalue := row { value := saved }
    residual := first (.value rowvalue)
    ! print (@ residual 4z, @ through_value 5z)
"#,
        b"(15, 25)\n",
    );

    let fixture = TempDir::with_script(
        "canon-arity",
        "bad.flx",
        "sq/1 => * . .\nthrough_value := &sq\nbad := through_value 5z\n",
    );
    let out = script_output(fixture.path(), ["check"], "bad.flx");
    assert!(
        !out.status.success() && out.stdout.is_empty(),
        "a value of function type must not acquire prefix arity: {out:?}"
    );
}

#[test]
fn preferred_products_power_and_collection_spellings_execute() {
    check_and_run(
        r#"<< "math"

!^ =>
    ! print (** 2z 3n, *. [1z 2z] [3z 4z], math.sqrt 4q)
    ! print ([: 2n [1z 2z 3z], :] 1n [1z 2z 3z], sect 1n 2n [1z 2z 3z])
    ! print (,. [[1z] [2z]], |: (form [2n 1n] [3z 4z]))
"#,
        b"(8, [(1, 3) (2, 4)], 2)\n([1 2], [2 3], [1 2])\n([1 2], array [1 2] [3 4])\n",
    );
}

#[test]
fn operatoria_and_fluxus_use_distinct_registered_spellings() {
    // A lazy pull is observable here: processing the second item would fail.
    check_and_run(
        r#"<< "stream"

inc/1 : z -> z => + . 1z
push/1 : z -> z => @>^ 2n inc
fault(x: z): z := // 1z x
applied := @:: (?1 &push) (?1 1z)
deferred := stream.map &fault (stream.from [1z 0z])
pulled := stream.collect (stream.take 1n deferred)

!^ =>
    ! print (applied, pulled)
"#,
        b"(?1 3, [1])\n",
    );

    for (name, arity) in [
        ("@::", 2),
        ("@>>", 2),
        ("@>/", 2),
        ("@>~", 1),
        ("@>^", 2),
        ("@>#", 2),
        ("@>*", 1),
        ("stream.take", 2),
        ("stream.fold", 3),
    ] {
        let out = flux().args(["doc", name]).output().expect("flux doc");
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        let stdout = String::from_utf8(out.stdout).expect("text output");
        assert!(
            stdout.lines().any(|line| line == format!("Arity: {arity}")),
            "{name}: {stdout}"
        );
    }
}
