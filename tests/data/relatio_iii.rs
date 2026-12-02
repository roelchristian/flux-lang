use super::specialised_arrays::{equivalent_canonical as equivalent, Outcome};
use crate::support::{canonical_flux, reject_script, TempDir};

const FIXTURE: &str = r#"
<< df
ledger := #[.{id := ?1 1z, due := 10z, paid := 3z} .{id := ?0, due := 7z, paid := 5z} .{id := ?1 9z, due := 6z, paid := 2z} .{id := ?1 1z, due := 11z, paid := 4z}]
accounts := #[.{id := ?1 1z, name := "a"} .{id := ?1 1z, name := "b"} .{id := ?0, name := "c"}]
none : #.{id: ?z, name: s} := #[]
"#;

#[test]
fn join_projection_preserves_duplicate_order_and_typed_optional_right_rows() {
    equivalent(
        &format!(
            r#"{FIXTURE}
projected := *=[.id]{{id := .1.id, customer := .2.name, variance := - .1.due .1.paid}} ledger accounts
left := *?[.id]{{customer := @: .name .2}} ledger accounts
empty := *=[.id]{{customer := .2.name, variance := - .1.due .1.paid}} ledger none
with_accounts => *=[.id]{{customer := .2.name}} accounts
!^ =>
    ! print (.customer projected, .variance projected, .customer left)
    ! print (.customer empty, .variance empty, .customer (with_accounts ledger))
"#,
        ),
        Outcome::Ok(
            "([a b c a b], [7 7 2 7 7], [?1 a ?1 b ?1 c ?0 ?1 a ?1 b])\n([], [], [a b c a b])\n",
        ),
        &[],
    );
}

#[test]
fn semi_and_anti_have_the_same_stable_occurrences_as_the_named_kernels() {
    equivalent(
        &format!(
            r#"{FIXTURE}
kept := *?+[.id] ledger accounts
discarded := *?0[.id] ledger accounts
control_kept := df.semi .id .id ledger accounts
control_discarded := df.anti .id .id ledger accounts
!^ =>
    ! print (.due kept, .due discarded)
    ! print (.due control_kept, .due control_discarded)
    ! print (.due (*?+[.id] ledger none), .due (*?0[.id] ledger none))
"#,
        ),
        Outcome::Ok("([10 7 11], [6])\n([10 7 11], [6])\n([], [10 7 6 11])\n"),
        &[],
    );
}

#[test]
fn projection_checks_duplicates_and_does_not_unwrap_an_optional_row() {
    for (suffix, reason) in [
        (
            "*=[.id]{name := .2.name, name := .2.name}",
            "duplicate record field",
        ),
        ("*?[.id]{name := .2.name}", "cannot select .name"),
        ("*=[.id]{}", "requires at least one field"),
    ] {
        let fixture = TempDir::with_script(
            "relatio-projection-rejection",
            "test.flx",
            &format!(
                "{FIXTURE}\nbad := {suffix} ledger accounts\n!^ =>\n    ! print \"unreachable\"\n"
            ),
        );
        reject_script(&fixture, "test.flx", &[reason]);
    }
}

#[test]
fn projected_join_attachment_round_trips_in_formatter() {
    let fixture = TempDir::with_script(
        "relatio-projection-format",
        "test.flx",
        &format!("{FIXTURE}\na := *=[.id]{{ .2.name, variance := - .1.due .1.paid}} ledger accounts\nb := *?+[.id] ledger accounts\n"),
    );
    let format = || {
        let out = canonical_flux()
            .current_dir(fixture.path())
            .args(["fmt", "test.flx"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let once = format();
    assert!(once.contains("*=[.id]{"), "{once}");
    assert!(once.contains("*?+[.id]"), "{once}");
    std::fs::write(fixture.path().join("test.flx"), &once).unwrap();
    assert_eq!(format(), once);
}

#[test]
fn join_admission_happens_before_projection_construction() {
    equivalent(
        r#"left := #[.{id := 1z} .{id := 1z} .{id := 1z}]
right := #[.{id := 1z} .{id := 1z} .{id := 1z}]
!^ =>
    ! print "entered"
    ! print # (*=[.id]{fail := @= (// 1z 0z)} left right)
"#,
        Outcome::Fault {
            stdout: "entered\n",
            diagnostic: &["join output row limit exceeded"],
        },
        &[("FLUX_MAX_ELEMENTS", "6")],
    );
}

#[test]
fn join_variants_are_recognized_only_before_attached_key_brackets() {
    let tokens =
        flux_lang::lexer::lex_canonical("*?+[.id] *?0[.id] *? +[.id] *?0 *?+ [1z]").unwrap();
    let tokens: Vec<_> = tokens.iter().map(|token| token.text.as_str()).collect();
    assert_eq!(
        tokens,
        [
            "*?+", "[", ".id", "]", "*?0", "[", ".id", "]", "*?", "+", "[", ".id", "]", "*?", "0",
            "*?", "+", "[", "1z", "]",
        ]
    );
}
