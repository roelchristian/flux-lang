//! Executable contracts for the canonical grammar and public operator families.
use crate::support::{configure_execution, flux, script_command, script_output, TempDir};

fn check_and_run(source: &str, expected: &[u8]) {
    let fixture = TempDir::with_script("canon", "source.flx", source);
    let path = fixture.join("source.flx");
    let check = script_command(fixture.path(), ["check"], &path)
        .env_remove("FLUX_HISTORICAL_SYNTAX")
        .output()
        .unwrap();
    assert!(check.status.success(), "{check:?}");

    for args in [&[][..], &["run-hir"][..]] {
        for generic in [false, true] {
            let mut command = script_command(fixture.path(), args, &path);
            command.env_remove("FLUX_HISTORICAL_SYNTAX");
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
push/1 : z -> z => @** 2n inc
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
        ("@~", 1),
        ("@**", 2),
        ("@#", 2),
        ("@*:", 1),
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

#[test]
fn signa_modifiers_preserve_ordinary_tacit_and_reference_contracts() {
    check_and_run(
        r#"
add1 : z -> z => + . 1z
back/2 : z -> z -> z => @~ -
both : z -> z => @* * . .
times3 := @** 3n &add1
ordinary := @~ &-
reversed : z -> z -> z := @ &@~ &-
twice := @@ &@** (2n, &add1)
row_total : array[z] -> z => +/ ,.
rows : array[z] -> array[z] => @# 1n row_total
row_fn := @@ &@# (1n, &row_total)
outer/2 : array[z] -> array[z] -> array[z] => @*: +
outer_fn : array[z] -> array[z] -> array[z] := @ &@*: &+
a := form [2n 2n] [1z 2z 3z 4z]
b := form [2n] [4z 8z]
!^ =>
    ! print (back 3z 8z, @@ ordinary (3z, 8z), @@ reversed (3z, 8z), both 5z, @ times3 4z, @ twice 4z)
    ! print (,. rows a, ,. (@ row_fn a), ,. outer b b, ,. (@@ outer_fn (b, b)))
"#,
        b"(5, 5, 5, 25, 7, 6)\n([3 7], [3 7], [8 12 12 16], [8 12 12 16])\n",
    );
}

#[test]
fn signa_diagnostics_and_help_distinguish_syntax_status() {
    let fixture = TempDir::with_script("signa-diagnostic", "retired.flx", "flip := @>~ &-\n");
    let output = script_command(fixture.path(), ["check"], "retired.flx")
        .env_remove("FLUX_HISTORICAL_SYNTAX")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert!(diagnostic.contains("legacy modifier `@>~`"), "{diagnostic}");
    assert!(diagnostic.contains("write `@~`"), "{diagnostic}");
    fixture.write("current.flx", "flip := @~ &-\n");
    assert!(script_output(fixture.path(), ["check"], "current.flx")
        .status
        .success());

    let cases = [
        ("@>", "retired"),
        ("@?", "historical syntax only"),
        (";", "Separate stages inside a collection comprehension"),
        ("~=", "not implemented"),
        ("@>^", "Canonical spelling: @**"),
    ];
    for (spelling, detail) in cases {
        let help = flux().args(["doc", spelling]).output().unwrap();
        assert!(help.status.success(), "{help:?}");
        let text = String::from_utf8(help.stdout).unwrap();
        assert!(text.contains(detail), "{spelling}: {text}");
    }
    let help = flux().arg("doc").output().unwrap();
    let text = String::from_utf8(help.stdout).unwrap();
    let (active, rest) = text
        .split_once("Historical spellings (migration only):")
        .unwrap();
    let (historical, unimplemented) = rest.split_once("Recognized, not implemented:").unwrap();
    for (new, old) in [("@~", "@>~"), ("@**", "@>^"), ("@#", "@>#"), ("@*:", "@>*")] {
        assert!(active.split_whitespace().any(|word| word == new));
        assert!(!active.split_whitespace().any(|word| word == old));
        assert!(historical.split_whitespace().any(|word| word == old));
    }
    assert!(historical.split_whitespace().any(|word| word == "@?"));
    assert!(unimplemented.split_whitespace().any(|word| word == "~="));
}

#[test]
fn unexported_statistical_aliases_are_not_registry_entries() {
    for namespace in ["stats", "statistics"] {
        for operation in ["med", "var"] {
            let spelling = format!("{namespace}.{operation}");
            assert!(flux_lang::builtins::lookup(&spelling).is_none());
            let source = format!("<< {namespace}\nvalue := {spelling} [1z 2z]\n");
            let fixture = TempDir::with_script("unexported-stat", "source.flx", &source);
            let out = script_output(fixture.path(), ["check"], "source.flx");
            assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
            assert!(String::from_utf8_lossy(&out.stderr).contains(&spelling));
        }
    }
}

#[test]
fn legacy_standard_deviation_is_not_a_stat_sd_alias() {
    check_and_run(
        r#"<< stats
<< stat
values := [10000000000000000r 10000000000000002r]
!^ =>
    ! print (stats.sd values, stat.sd values)
"#,
        b"(?1 1.4142135623730951, ?1 1)\n",
    );
}

#[test]
fn retired_native_table_namespace_has_no_callable_exports() {
    let retired = TempDir::with_script("retired-table-namespace", "old.flx", "<< table\n");
    let output = script_output(retired.path(), ["check"], "old.flx");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown native namespace `table`"));
    let canonical = TempDir::with_script(
        "canonical-table-namespace",
        "new.flx",
        "<< \"df\" : table\nrows := #[.{x := 2z}]\nresult := table.take 1n rows\n!^ =>\n    ! print .x result\n",
    );
    let output = script_output(canonical.path(), ["run-hir"], "new.flx");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"[2]\n");
}
