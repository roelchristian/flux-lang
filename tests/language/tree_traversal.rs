//! Source-library traversal delegates operational ordering to checked evidence.
use crate::support::{canonical_flux, configure_execution, TempDir};

const ORDERED: &str = include_str!("../../examples/modules/traversal/ordered.flx");
const TREE: &str = include_str!("../../examples/modules/traversal/tree.flx");

#[test]
fn tree_traversal_is_ordered_without_eager_or_duplicated_callbacks() {
    let fixture = TempDir::with_script(
        "ordered-tree",
        "main.flx",
        r#"
<< "tree.flx" : trees

skip_opt(x: z): ?z := ? (= x 0z) ?0 (?1 (// x 0z))
skip_res(x: z): z^s := ? (= x 0z) (^0 "left") (^1 (// x 0z))
skip_seq(x: z): [z] := ? (= x 0z) [] [// x 0z]
observe(x: z): !z := ! =>
    printed := ! print x
    x

source := trees.node (trees.leaf 0z) (trees.node (trees.leaf 1z) (trees.leaf 2z))
as_optional : ?trees.tree[z] := trees.traverse &skip_opt source
as_result : trees.tree[z]^s := trees.traverse &skip_res source
as_sequence : [trees.tree[z]] := trees.traverse &skip_seq source
deferred : !trees.tree[z] := trees.traverse &observe source

!^ =>
    ! print (as_optional, as_result, as_sequence)
    ! print "constructed"
    ! print (trees.fold &- 10z (! deferred))
    ! print (trees.fold &- 10z (! deferred))
"#,
    );
    fixture.write("tree.flx", TREE);
    fixture.write("ordered.flx", ORDERED);
    let expected = "(?0, err left, [])\nconstructed\n0\n1\n2\n7\n0\n1\n2\n7\n";
    for generic in [false, true] {
        for mode in [None, Some("run-hir")] {
            let mut command = canonical_flux();
            command
                .current_dir(fixture.path())
                .args(mode)
                .arg("main.flx");
            configure_execution(&mut command, generic, &[]);
            let out = command.output().unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(out.stdout, expected.as_bytes());
        }
    }
}

#[test]
fn tree_actions_stop_after_a_fatal_left_effect() {
    let fixture = TempDir::with_script(
        "fatal-tree",
        "main.flx",
        r#"
<< "tree.flx" : trees

observe(x: z): !z :=
    good := ? (= x 0z) x (// x 0z)
    ! =>
        printed := ! print good
        // good 0z

source := trees.node (trees.leaf 0z) (trees.leaf 1z)
deferred : !trees.tree[z] := trees.traverse &observe source

!^ =>
    ! print "constructed"
    started := ! deferred
    ! print (trees.fold &+ 0z started)
"#,
    );
    fixture.write("tree.flx", TREE);
    fixture.write("ordered.flx", ORDERED);
    for generic in [false, true] {
        for mode in [None, Some("run-hir")] {
            let mut command = canonical_flux();
            command
                .current_dir(fixture.path())
                .args(mode)
                .arg("main.flx");
            configure_execution(&mut command, generic, &[]);
            let out = command.output().unwrap();
            assert_eq!(out.status.code(), Some(1));
            assert!(String::from_utf8_lossy(&out.stderr).contains("division by zero"));
            // If the second callback were constructed before the left action
            // forced, its own fatal division would suppress this print.
            assert_eq!(out.stdout, b"constructed\n0\n");
        }
    }
}
