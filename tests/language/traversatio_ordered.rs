use super::fixture::Fixture;
use crate::support::ordered_traversal::{
    write_modules, Case, ACTION_CALLS, BOX, NOMINAL_CALLS, STRICT_CALLS,
};

fn accepts(case: Case) {
    let fixture = Fixture::canonical(case.source);
    write_modules(|file, source| fixture.write(file, source));
    fixture.accepts("", case.stdout);
}

#[test]
fn strict_wrapper_traverses_and_collects_at_the_native_short_circuit_boundary() {
    accepts(STRICT_CALLS);
}

#[test]
fn action_wrapper_keeps_callback_construction_and_effects_suspended_and_replays() {
    accepts(ACTION_CALLS);
}

#[test]
fn nominal_structure_keeps_the_checked_effect_wrapper_when_delegating() {
    accepts(NOMINAL_CALLS);
}

#[test]
fn registration_does_not_follow_from_applicative_or_accept_unsealed_carriers() {
    let consumer = r#"
<< "./strict.flx" : opt
visit(x: z): opt.box[z] := opt.wrap (?1 x)
bad := @>/ visit [1z]
"#;
    let declared = BOX.replace("CARRIER", "?~a");
    for (source, diagnostic) in [
        (
            declared.replace("traversal box ::\n    value\n", ""),
            "needs a concrete supported context",
        ),
        (
            declared.replace(
                "applicative box ::\n    pure := &pure\n    apply := &ap\n",
                "",
            ),
            "requires a separate explicit Applicative",
        ),
        (
            declared.replace("    value : ?~a", "    value : ?(?~a)"),
            "containing the payload in Optional or Action",
        ),
        (
            format!("{declared}\ntraversal box ::\n    value\n"),
            "duplicate ordered traversal declaration",
        ),
    ] {
        let fixture = Fixture::canonical(consumer);
        fixture.write("strict.flx", &source);
        let checked = fixture.cli("check", "");
        let stderr = String::from_utf8_lossy(&checked.stderr);
        assert!(
            !checked.status.success() && checked.stdout.is_empty(),
            "{stderr}"
        );
        assert!(stderr.contains(diagnostic), "{stderr}");
    }
}
