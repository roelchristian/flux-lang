use super::fixture::{
    accepts_canonical_script, canonical_execution_matrix, rejects_canonical, Fixture,
};

#[test]
fn source_callbacks_opt_in_without_reinterpreting_unmarked_arguments() {
    accepts_canonical_script(
        r#"
before := apply inc 4z
apply(f/1: z -> z, x: z): z := @ f x
plain(f: z -> z, x: z): z := @ f x
inc(x: z): z := + x 1z
square(x: z): z := * x x
maker(k: z): z -> z := \ x -> * x k

computed := =>
    inc := &square
    (apply inc 4z, apply (maker 3z) 4z)

shadowed := =>
    apply(f: z -> z, x: z): z := @ f x
    apply maker 3z 4z

apply_reduce(f/1: [z] -> ?z, xs: [z]): ?z := @ f xs
difference/2 => -
reduced => apply_reduce difference/ .

!^ =>
    ! print (before, apply &inc 4z, apply (* _ 2z) 4z, computed)
    ! print (plain &inc 4z, plain maker 3z 4z, shadowed)
    ! print (apply_reduce difference/ [10z 3z 2z], reduced [10z 3z 2z])
"#,
        "(5, 5, 8, (16, 12))\n(5, 12, 12)\n(?1 5, ?1 5)\n",
    );

    for (source, error) in [
        ("apply(f/1: z, x: z): z := x\n", "argument domains"),
        ("apply(f/2: z -> z, x: z): z := x\n", "callback parameter"),
        ("apply(f /1: z -> z, x: z): z := x\n", "adjacent"),
        (
            "plain(f: z -> z, x: z): z := @ f x\ninc => + . 1z\nout := plain inc 4z\n",
            "missing operand 2",
        ),
    ] {
        rejects_canonical(source, &[error]);
    }
}

#[test]
fn source_callback_roles_agree_through_aliases_tacit_arity_and_formatting() {
    let fx = Fixture::canonical(
        r#"
<< "./lib.flx" : left
<< "./lib.flx" : right

inferred => left.apply (+ _ 2z) .
copy/1 => right.apply right.inc .

!^ =>
    ! print (left.apply left.inc 3z, right.apply &right.inc 3z, inferred 3z, copy 3z)
"#,
    );
    fx.write(
        "lib.flx",
        ">> (apply, inc)\napply(f/1: z -> z, x: z): z := @ f x\ninc : z -> z => + . 1z\n",
    );

    let execute = || {
        canonical_execution_matrix(&fx, &[], |out| {
            assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
            assert_eq!(out.stdout, b"(4, 4, 5, 4)\n");
        });
    };

    execute();
    let export = flux_lang::interface_path(fx.path().join("lib.flx")).unwrap();
    let apply = export
        .exports
        .iter()
        .find(|item| item.member.name == "apply")
        .unwrap();
    assert_eq!(apply.member.unary_callback_slots, 1);
    let public = crate::support::canonical_flux()
        .current_dir(fx.path())
        .args(["interface", "lib.flx"])
        .output()
        .unwrap();
    assert!(public.status.success());
    assert!(String::from_utf8_lossy(&public.stdout).contains("callable/2 callbacks[1] apply"));

    let formatted = flux_lang::format_path(fx.path().join("main.flx")).unwrap();
    fx.write("main.flx", &formatted);
    assert_eq!(
        flux_lang::format_path(fx.path().join("main.flx")).unwrap(),
        formatted
    );
    let provider = flux_lang::format_path(fx.path().join("lib.flx")).unwrap();
    assert!(provider.contains("f/1: z -> z"), "{provider}");
    fx.write("lib.flx", &provider);
    execute();

    // Same callable arity and type, different authored lexical interface.
    fx.write("lib.flx", &provider.replace("f/1:", "f:"));
    let rejected = fx.cli("check", "");
    assert!(!rejected.status.success(), "{rejected:?}");
}
