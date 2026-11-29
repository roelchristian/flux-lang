use super::repl::repl_output;
use crate::support::{flux, TempDir};
use std::fs;

#[test]
fn language_release_is_consistent_across_the_public_surfaces() {
    let release = include_str!("../../language-release.txt").trim_end();
    let (draft, name) = release.split_once(' ').unwrap();
    assert_eq!(flux_lang::LANGUAGE_DRAFT, draft);
    assert_eq!(flux_lang::LANGUAGE_RELEASE, name);

    let label = format!("**Draft {release}**");
    for (filename, contents) in [
        ("README.md", include_str!("../../README.md")),
        (
            "docs/specification.md",
            include_str!("../../docs/specification.md"),
        ),
    ] {
        assert!(
            contents.lines().take(8).any(|line| line.contains(&label)),
            "{filename} must advertise the current language draft"
        );
    }
    let changelog = include_str!("../../CHANGELOG.md");
    let latest = changelog
        .lines()
        .find_map(|line| line.strip_prefix("## Draft "));
    assert_eq!(latest, Some(release));

    let version = flux().arg("--version").output().unwrap();
    assert!(version.status.success() && version.stderr.is_empty());
    let stdout = String::from_utf8(version.stdout).unwrap();
    assert!(
        stdout.lines().eq([
            format!("Flux Draft {release}"),
            format!("Implementation: {}", env!("CARGO_PKG_VERSION")),
        ]),
        "{stdout}"
    );
}

#[test]
fn native_discovery_shares_the_registry() {
    for (args, terms) in [
        (
            &["--help"][..],
            &["doc [NAME]", "phases FILE", "plan FILE", "run-hir FILE"][..],
        ),
        (
            &["doc", "lin.solve"][..],
            &["lin.solve", "linerr", "rational"][..],
        ),
        (&["doc", "@:"][..], &["@:", "arity", "map"][..]),
    ] {
        let out = flux().args(args).output().unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{args:?}");
        for term in terms {
            assert!(
                stdout
                    .to_ascii_lowercase()
                    .contains(&term.to_ascii_lowercase()),
                "{stdout}"
            );
        }
    }
    let out = flux().args(["doc", "lin"]).output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("lin.solve"));
    let out = flux().args(["doc", "not.a.builtin"]).output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty());
}

#[test]
fn repl_tool_commands_stay_static_until_an_explicit_evaluation() {
    let input = concat!(
        "held := io.print \"do not execute\";\n",
        "--- The exact square.\n",
        "sq(x:q):q := * x x;\n",
        ":sig sq\n",
        ":doc sq\n",
        ":scope\n",
        ":modules\n",
        ":type ! held\n",
        ":time ! io.print \"once\"\n",
        ":reset\n",
        ":q 5\n",
        ":quit\n",
    );
    let out = repl_output(input);
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        out.status.success() && stderr.is_empty(),
        "{stderr}\n{stdout}"
    );
    assert!(stdout.contains("The exact square."), "{stdout}");
    assert!(
        stdout.contains("()^ioerr") && stdout.contains("5 : q"),
        "{stdout}"
    );
    assert!(stdout.contains("elapsed: "), "{stdout}");
    assert_eq!(
        stdout.lines().filter(|line| *line == "once").count(),
        1,
        "{stdout}"
    );
    assert!(
        !stdout.contains("do not execute") && !stdout.contains("flux> "),
        "{stdout}"
    );
}

#[test]
fn static_inspection_does_not_evaluate_a_failing_initializer() {
    let out = repl_output(concat!(
        "trap:q := / 1q 0q;\n",
        ":type trap\n",
        ":scope\n",
        ":help /\n",
        ":quit\n",
    ));
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.starts_with("q\n") && stdout.contains("trap"),
        "{stdout}"
    );
}

#[test]
fn explicit_view_is_bounded_and_never_emits_terminal_controls_from_values() {
    let out = repl_output(concat!(
        ":set ascii on\n",
        ":view \"a\\u{1b}[2J\"\n",
        ":view form [1000n] (.. 1z 1000z)\n",
        ":quit\n",
    ));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{:?}",
        out.stderr
    );
    assert!(stdout.is_ascii() && !stdout.contains('\u{1b}'), "{stdout}");
    assert!(stdout.contains("1000") && stdout.len() < 2_000, "{stdout}");
}

#[test]
fn phases_keeps_machine_protocol_and_runs_script_once() {
    let dir = TempDir::new("instrumenta-phases");
    let path = dir.join("run.flx");
    fs::write(&path, "!^{ ! print \"once\"; };\n").unwrap();
    let out = flux().arg("phases").arg(&path).output().unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"once\n");
    let diagnostics = String::from_utf8(out.stderr).unwrap();
    let keys = diagnostics
        .lines()
        .map(|line| {
            let (key, ns) = line.split_once('\t').expect("timing pair");
            assert!(ns.parse::<u128>().is_ok(), "{line}");
            key
        })
        .collect::<Vec<_>>();
    assert_eq!(
        keys,
        [
            "parse_ns",
            "resolve_ns",
            "infer_ns",
            "elaborate_ns",
            "eval_ns"
        ]
    );
}

#[test]
fn repl_presents_deferred_query_without_running_its_predicate() {
    let out = repl_output(concat!(
        "<< \"query\";\n",
        "sample :: { reading:z; };\n",
        "rows:#sample := #[sample { reading := 1z; }];\n",
        "predicate(x:sample):b := = (/ .reading x 0z) 1q;\n",
        ":view query.filter &predicate (query.from rows)\n",
        ":quit\n",
    ));
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        out.status.success() && stderr.is_empty(),
        "{stderr}\n{stdout}"
    );
    assert!(stdout.contains("<query>"), "{stdout}");
}
