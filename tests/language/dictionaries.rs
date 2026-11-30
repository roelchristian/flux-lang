//! Executable dictionary literals preserve authored pair order under both CLI entry points.
use super::fixture::{rejects, Fixture};

#[test]
fn typed_dictionaries_are_ordered_and_reuse_collection_operations() {
    Fixture::new(
        r#"
inc/1 : z -> z => + . 1z
pair(k:~a,v:~b):{~a:~b} | hash ~a := #{ k : v }
items := #{ "south" : 11z; "north" : 8z; }
empty:{s:z} := #{}
lookup:s->{s:z}->?z := &.:
!^ =>
    ! print (items, @: &inc items, # empty, .: "none" items)
    ! print (.: 2d (pair 2.00d "two"), .: 8z (pair 8z "eight"), @@ lookup ("north", items))
"#,
    )
    .accepts(
        "",
        "(#{south : 11; north : 8}, #{south : 12; north : 9}, 0, ?0)\n(?1 two, ?1 eight, ?1 8)\n",
    );
}

#[test]
fn literal_interleaves_effectful_keys_and_values_exactly_once() {
    Fixture::new(
        r#"
<< "io"
!^ =>
    items := #{ (^? ! io.readln) : (^? ! io.readln); (^? ! io.readln) : (^? ! io.readln) }
    next := ^? ! io.readln
    ! print (items, next)
"#,
    )
    .accepts("a\nb\nc\nd\ne\n", "(#{?1 a : ?1 b; ?1 c : ?1 d}, ?1 e)\n");
}

#[test]
fn construction_preserves_key_and_value_type_constraints() {
    rejects("x := #{}", &["empty dictionary", "annotation"]);
    rejects("x : {[z]:s} := #{}", &["hash"]);
    rejects("x := #{ [1z] : 9z }", &["hash"]);
    rejects("x := #{ 1z : 9z; 2z : \"nine\" }", &["z", "s"]);
    rejects("x := #{ 1z : 9z; \"key\" : 2z }", &["z", "s"]);
    rejects("x := #{ 1z : 2z 3z : 4z }", &["expected"]);
}

#[test]
fn derived_structural_and_nominal_keys_obey_key_equivalence() {
    Fixture::new(
        r#"
code[~a] ::
    | red ~a
    | blue ~a
d := #{ red 3.00d : "r"; blue 3.0d : "b" }
t := #{ .{ x:=1.00d; y:=-0r } : 11z }
!^ =>
    ! print (.: (red 3d) d, .: (blue 3d) d, .: .{ y:=0r; x:=1d } t)
"#,
    )
    .accepts("", "(?1 r, ?1 b, ?1 11)\n");
}

#[test]
fn dictionary_equality_preserves_structural_key_and_value_semantics() {
    use flux_lang::RuntimeOptions;

    let source = r#"
code[~a] ::
    | red ~a
    | blue ~a
first := #{ .{ slot := 7z; code := red ((?1 -0r), 1.00d) } : "red"; .{ slot := 8z; code := blue (?0, -12.300d) } : "blue" }
second := #{ .{ code := blue (?0, -12.3d); slot := 8z } : "blue"; .{ code := red ((?1 0r), 1d); slot := 7z } : "red" }
different_key := #{ .{ code := blue (?0, -12.3d); slot := 8z } : "blue"; .{ code := blue ((?1 0r), 1d); slot := 7z } : "red" }
different_value := #{ .{ code := blue (?0, -12.3d); slot := 8z } : "blue"; .{ code := red ((?1 0r), 1d); slot := 7z } : "wrong" }
!^ =>
    ! print (== first second, == first different_key, == first different_value)
"#;
    let expected = "(1b, 0b, 0b)\n";
    Fixture::new(source).accepts("", expected);
    for optimize in [false, true] {
        let output = run_historical(
            source,
            RuntimeOptions {
                optimize,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(output.stdout, expected);
    }
}

fn run_historical(
    source: &str,
    options: flux_lang::RuntimeOptions,
) -> Result<flux_lang::eval::Output, flux_lang::Error> {
    flux_lang::run_source_with_options_and_syntax(
        source,
        options,
        flux_lang::SyntaxPolicy::Historical,
    )
}

#[test]
fn dictionary_rejects_duplicate_before_value_but_not_before_an_earlier_failure() {
    use flux_lang::RuntimeOptions;
    for optimize in [false, true] {
        for (source, text, key) in [
            (
                "x := #{ 1.00d : 17q; 1.0d : (/ 1q 0q) }",
                "duplicate dictionary key",
                "1.0d",
            ),
            (
                "x := #{ (0r, 1d) : 17q; (-0r, 1.00d) : (/ 1q 0q) }",
                "duplicate dictionary key",
                "(-0r, 1.00d)",
            ),
            (
                "x := #{ 1z : (/ 1q 0q); 1z : 17q }",
                "division by zero",
                "(/ 1q 0q)",
            ),
            (
                "x := #{ 1q : 17q; (/ 1q 0q) : 17q }",
                "division by zero",
                "(/ 1q 0q)",
            ),
        ] {
            let err = run_historical(
                source,
                RuntimeOptions {
                    optimize,
                    ..Default::default()
                },
            )
            .unwrap_err();
            assert!(err.message.contains(text), "{err}");
            let span = err.structured().unwrap().primary;
            assert_eq!(&source[span.start..span.end], key, "{err}");
        }
    }
}

#[test]
fn dictionary_formatter_preserves_parse_recheck_and_source_structure() {
    let original = Fixture::new("d := #{\"b\":3z;\"a\":4z}\n!^ =>\n    ! print d\n");
    let once = original.cli("fmt", "");
    assert!(
        once.status.success(),
        "{}",
        String::from_utf8_lossy(&once.stderr)
    );
    let once = String::from_utf8(once.stdout).unwrap();
    let again = Fixture::new(&once);
    assert_eq!(again.cli("fmt", "").stdout, once.as_bytes());
    again.accepts("", "#{b : 3; a : 4}\n");
}

#[test]
fn dictionary_key_and_allocation_admission_follow_host_policy() {
    use flux_lang::{ResourcePolicy, RuntimeOptions};
    for optimize in [false, true] {
        let check_limit = |src, max_elements, max_memory, phrase| {
            let err = run_historical(
                src,
                RuntimeOptions {
                    optimize,
                    resources: ResourcePolicy {
                        max_elements,
                        max_memory,
                        ..Default::default()
                    },
                },
            )
            .unwrap_err();
            assert!(err.message.contains(phrase), "{err}");
        };
        check_limit(
            "x := #{ 1z : 3z; 2z : 4z }",
            1,
            1 << 20,
            "collection element limit",
        );
        let big = "x".repeat(8192);
        check_limit(
            &format!("x := #{{ \"{big}\" : 1z }}"),
            20,
            4096,
            "tracked runtime memory",
        );
        let key = "170141183460469231731687303715884105739";
        let data = format!("x := #{{ {key}z : 3z; {key}z : 4z }}");
        let err = run_historical(
            &data,
            RuntimeOptions {
                optimize,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.message.contains("duplicate dictionary key"), "{err}");
    }
}

#[test]
fn literal_strict_bottom_transfers_to_its_lexical_boundary() {
    Fixture::new(
        r#"
key_fail(u:()):{z:z}^s := ^ =>
    #{ (^: "bad key") : 8z }
value_fail(u:()):{z:z}^s := ^ =>
    #{ 1z : (^: "bad value") }
!^ =>
    ! print (key_fail (), value_fail ())
"#,
    )
    .accepts("", "(err bad key, err bad value)\n");
}

#[test]
fn dictionary_copies_keep_reservations_and_aliases_share_them() {
    use flux_lang::{ResourcePolicy, RuntimeOptions};
    let literal = format!(
        "#{{ {} }}",
        (0..16)
            .map(|i| format!("{i}z : {i}z"))
            .collect::<Vec<_>>()
            .join("; ")
    );
    let program = |source: &str| {
        let mut text = format!("first := {literal}\n");
        for i in 0..12 {
            text.push_str(&format!("d_{i} := {source}\n"));
        }
        text
    };
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            resources: ResourcePolicy {
                max_memory: 8192,
                ..Default::default()
            },
        };
        run_historical(&program("first"), options).unwrap();
        let err = run_historical(&program(&literal), options).unwrap_err();
        assert!(err.message.contains("tracked runtime memory"), "{err}");
        run_historical(
            &program(&literal),
            RuntimeOptions {
                resources: ResourcePolicy {
                    max_memory: 65536,
                    ..options.resources
                },
                ..options
            },
        )
        .unwrap();
    }
}
