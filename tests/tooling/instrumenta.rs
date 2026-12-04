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
    let first_index_link = changelog
        .lines()
        .find_map(|line| line.strip_prefix("| ["))
        .and_then(|line| line.split_once("](#"))
        .and_then(|(range, rest)| rest.split_once(')').map(|(anchor, _)| (range, anchor)))
        .expect("the changelog index must link to the latest numbered draft");
    assert_eq!(first_index_link.0.split('–').next(), Some(draft));
    let latest_anchor: String = format!("draft {release}")
        .to_lowercase()
        .chars()
        .filter_map(|ch| match ch {
            ' ' => Some('-'),
            '-' | '_' => Some(ch),
            _ if ch.is_alphanumeric() => Some(ch),
            _ => None,
        })
        .collect();
    assert_eq!(first_index_link.1, latest_anchor);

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
        "held := io.print \"do not execute\"\n",
        "--- The exact square.\n",
        "sq(x:q):q := * x x\n",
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
fn checked_action_bounds_are_static_and_replay_remains_explicit() {
    use crate::support::{canonical_flux, piped_output};

    let transcript = concat!(
        "<< \"act\"\n",
        "quiet : !{} z := act.pure 5z\n",
        "plan : !{console_output} (()^ioerr) := print \"visible effect\"\n",
        "say(text:s): !{console_output} (()^ioerr) := print text\n",
        "say_also(text:s, ignored:z): !{console_output} (()^ioerr) := print text\n",
        "loose := plan\n",
        ":sig quiet\n",
        ":type quiet\n",
        ":type quiet\n",
        ":sig plan\n",
        ":type plan\n",
        ":sig say\n",
        ":type &say\n",
        ":type say \"inspect direct call\"\n",
        ":type @ &say \"inspect first-class call\"\n",
        ":type @@ &say_also (\"inspect tuple call\", 3z)\n",
        ":sig loose\n",
        ":type loose\n",
        ":type ! plan\n",
        ":type print \"inspect builtin\"\n",
        ":history\n",
        "! plan\n",
        ":replay 1\n",
        ":history\n",
        ":quit\n",
    );
    let output = piped_output(&mut canonical_flux(), transcript.as_bytes());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        output.status.success() && stderr.is_empty(),
        "{stderr}\n{stdout}"
    );
    let lines = stdout.lines().collect::<Vec<_>>();
    assert!(lines[0].starts_with("quiet : ") && lines[0].ends_with("[value] [action effects: {}]"));
    assert_eq!(lines[1], lines[2]); // Same checked-expression cache entry.
    assert!(lines[1].ends_with("[action effects: {}]"), "{stdout}");
    assert!(
        lines[3].starts_with("plan : ")
            && lines[3].ends_with("[value] [action effects: {console_output}]")
    );
    assert!(
        lines[4].ends_with("[action effects: {console_output}]"),
        "{stdout}"
    );
    assert!(
        lines[5].starts_with("say : ")
            && lines[5].ends_with("[callable/1] [action effects: {console_output}]")
    );
    for line in &lines[6..10] {
        assert!(
            line.ends_with("[action effects: {console_output}]"),
            "{stdout}"
        );
    }
    assert!(
        lines[10].starts_with("loose : ") && lines[10].ends_with("[value]"),
        "{stdout}"
    );
    for line in &lines[11..14] {
        assert!(!line.contains("action effects"), "{stdout}");
    }
    assert_eq!(lines[14], "visible effect", "{stdout}");
    assert_eq!(lines[16], "visible effect", "{stdout}");
    assert_eq!(lines[18..], ["1  ! plan", "2  ! plan"], "{stdout}");
    assert!(!stdout.contains("inspect "), "{stdout}");
}

#[test]
fn quantified_action_bounds_are_visible_without_forcing() {
    use crate::support::{canonical_flux, piped_output};

    let dir = TempDir::with_script(
        "repl-quantified-action",
        "rows.flx",
        concat!(
            ">> (pass, total)\n",
            "pass(plan:!{~e} z): !{~e} z := plan\n",
            "total(a:!{~left} z, b:!{~right} z): !{~right,~left} z := @::2 + a b\n",
        ),
    );
    let declarations = dir.join("session.flx");
    fs::write(
        &declarations,
        concat!(
            "<< \"./rows.flx\" : r\n",
            "pending : !{console_output} z := ! =>\n",
            "    logged := ! print \"never forced during inspection\"\n",
            "    3z\n",
        ),
    )
    .unwrap();
    let input = format!(
        concat!(
            ":load \"{}\"\n",
            ":sig r.pass\n",
            ":sig r.total\n",
            ":type &r.pass\n",
            ":type r.total pending pending\n",
            ":type ! (r.pass pending)\n",
            ":history\n",
            ":quit\n",
        ),
        declarations.display(),
    );
    let out = piped_output(&mut canonical_flux(), input.as_bytes());
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        out.status.success() && stderr.is_empty(),
        "{stderr}\n{stdout}"
    );
    let lines = stdout.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 6, "{stdout}");
    assert!(lines[1].starts_with("r.pass : "), "{stdout}");
    assert!(lines[2].starts_with("r.total : "), "{stdout}");
    for (line, row, params) in [
        (1, "~e", "1: ~e"),
        (2, "~left, ~right", "1: ~left, 2: ~right"),
        (3, "~e", "1: ~e"),
    ] {
        assert!(
            lines[line].ends_with(&format!(
                "[action effects: {{{row}}}] [action effect parameters: {{{params}}}]"
            )),
            "{stdout}"
        );
    }
    assert_eq!(
        lines[4], "!z [action effects: {console_output}]",
        "{stdout}"
    );
    assert_eq!(lines[5], "z", "{stdout}");
}

#[test]
fn static_inspection_does_not_evaluate_a_failing_initializer() {
    let out = repl_output(concat!(
        "trap:q := / 1q 0q\n",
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
    fs::write(&path, "!^ =>\n    ! print \"once\"\n").unwrap();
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
fn phases_optional_detail_separates_actual_startup_and_root_without_repeating_output() {
    const SOURCE: &str = "start := + 1n 2n\n!^ =>\n    ! print \"once\"\n    ! print start\n";
    let dir = TempDir::with_script("instrumenta-phase-detail", "root.flx", SOURCE);
    for backend in ["hir", "vm"] {
        for optimize in ["0", "1"] {
            let invoke = |detail, metrics| {
                flux()
                    .current_dir(dir.path())
                    .args(["--backend", backend, "phases", "root.flx"])
                    .env("FLUX_TRANSITUS_PHASE_DETAIL", detail)
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_MACHINA_METRICS", metrics)
                    .env("FLUX_EXECUTION_METRICS", metrics)
                    .output()
                    .unwrap()
            };
            let ordinary = invoke("0", "0");
            let measured = invoke("1", "0");
            assert!(ordinary.status.success(), "{ordinary:?}");
            assert_eq!(measured.status, ordinary.status, "{measured:?}");
            assert_eq!(measured.stdout, b"once\n3\n");
            assert_eq!(measured.stdout, ordinary.stdout);
            let plain = std::str::from_utf8(&ordinary.stderr).unwrap();
            assert_eq!(plain.lines().count(), 5, "{plain}");
            let detailed = std::str::from_utf8(&measured.stderr).unwrap();
            let keys = detailed
                .lines()
                .map(|line| line.split_once('\t').unwrap())
                .collect::<Vec<_>>();
            assert_eq!(
                keys.iter().take(5).map(|(key, _)| *key).collect::<Vec<_>>(),
                plain
                    .lines()
                    .map(|line| line.split_once('\t').unwrap().0)
                    .collect::<Vec<_>>()
            );
            let mut fields = vec!["runtime_phase_schema"];
            if backend == "vm" {
                fields.push("executable_admission_ns");
            }
            fields.extend(["runtime_startup_ns", "root_execution_ns"]);
            assert_eq!(
                keys.iter().skip(5).map(|(key, _)| *key).collect::<Vec<_>>(),
                fields
            );
            assert_eq!(keys[5].1, "1");
            let accounted: u128 = keys
                .iter()
                .skip(6)
                .map(|(_, ns)| ns.parse::<u128>().unwrap())
                .sum();
            assert!(
                accounted <= keys[4].1.parse::<u128>().unwrap(),
                "{detailed}"
            );

            let with_metrics = invoke("1", "1");
            assert_eq!(with_metrics.status, measured.status, "{with_metrics:?}");
            assert_eq!(with_metrics.stdout, measured.stdout);
            let metrics = std::str::from_utf8(&with_metrics.stderr).unwrap();
            let find = |key| {
                metrics
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once('\t')?;
                        (name == key).then(|| value.parse::<usize>().unwrap())
                    })
                    .unwrap()
            };
            assert_eq!(find("runtime_phase_schema"), 1);
            assert!(find("work_units") > 0);
            assert_eq!(find("scalar_vm_instructions") > 0, backend == "vm");
            assert_eq!(find("hir_dispatches") > 0, backend == "hir");
        }
    }
}

#[test]
fn phases_v2_reconciles_exclusive_children_and_keeps_authored_status() {
    const SOURCE: &str =
        "start := + 1n 2n\n!^ =>\n    ! print \"once\"\n    ! print start\n    7n\n";
    let dir = TempDir::with_script("instrumenta-phase-detail-v2", "root.flx", SOURCE);
    for backend in ["hir", "vm"] {
        for optimize in ["0", "1"] {
            let measured = flux()
                .current_dir(dir.path())
                .args(["--backend", backend, "phases", "root.flx"])
                .env("FLUX_TRANSITUS_PHASE_DETAIL", "2")
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_MACHINA_METRICS", "0")
                .env("FLUX_EXECUTION_METRICS", "0")
                .output()
                .unwrap();
            assert_eq!(measured.status.code(), Some(7), "{measured:?}");
            assert_eq!(measured.stdout, b"once\n3\n");
            let stderr = std::str::from_utf8(&measured.stderr).unwrap();
            let fields = stderr
                .lines()
                .map(|line| {
                    let (key, value) = line.split_once('\t').unwrap();
                    (key, value.parse::<u128>().unwrap())
                })
                .collect::<std::collections::BTreeMap<_, _>>();
            assert_eq!(fields.len(), if backend == "vm" { 23 } else { 22 });
            assert_eq!(fields["runtime_phase_schema"], 2);
            assert_eq!(
                fields.contains_key("executable_admission_ns"),
                backend == "vm"
            );
            let admission = fields.get("executable_admission_ns").copied().unwrap_or(0);
            let sum = |names: &[&str]| names.iter().map(|name| fields[name]).sum::<u128>();
            assert_eq!(
                admission,
                sum(&[
                    "executable_lowering_ns",
                    "executable_verification_ns",
                    "executable_preparation_ns",
                ])
            );
            assert_eq!(
                fields["eval_ns"],
                admission
                    + sum(&[
                        "runtime_startup_ns",
                        "root_execution_ns",
                        "runtime_settlement_ns",
                        "runtime_other_ns",
                    ])
            );
            assert!(
                fields["frontend_prepare_ns"]
                    >= sum(&["parse_ns", "resolve_ns", "infer_ns", "elaborate_ns"])
            );
            assert_eq!(fields["executable_cache_hits"], 0);
            assert_eq!(
                fields["executable_cache_misses"],
                u128::from(backend == "vm")
            );
            assert_eq!(fields["executable_lowering_attempts"] > 0, backend == "vm");
            assert_eq!(
                fields["executable_verification_attempts"] > 0,
                backend == "vm"
            );
            assert_eq!(fields["startup_render_ns"], 0);
            assert_eq!(fields["startup_host_io_ns"], 0);
            assert!(sum(&["root_render_ns", "root_host_io_ns"]) <= fields["root_execution_ns"]);
        }
    }
}

#[test]
fn phases_optional_detail_does_not_publish_partial_attribution_or_force_entryless_input() {
    let dir = TempDir::new("instrumenta-phase-detail-negative");
    fs::write(dir.join("empty.flx"), "limit := 0n\n").unwrap();
    fs::write(
        dir.join("fault.flx"),
        "limit := 0z\n!^ =>\n    ! print \"before\"\n    ! print (// 1z limit)\n",
    )
    .unwrap();
    let invoke = |file, detail| {
        flux()
            .current_dir(dir.path())
            .args(["--backend", "hir", "phases", file])
            .env("FLUX_TRANSITUS_PHASE_DETAIL", detail)
            .env("NO_COLOR", "1")
            .env_remove("FLUX_MACHINA_METRICS")
            .output()
            .unwrap()
    };
    for schema in ["1", "2"] {
        let empty = invoke("empty.flx", schema);
        assert!(empty.status.success(), "{empty:?}");
        assert!(empty.stdout.is_empty());
        assert_eq!(
            std::str::from_utf8(&empty.stderr).unwrap().lines().count(),
            5
        );
        let before = invoke("fault.flx", "0");
        let detailed = invoke("fault.flx", schema);
        assert!(!detailed.status.success(), "{detailed:?}");
        assert_eq!(detailed.status, before.status);
        assert_eq!(detailed.stdout, b"before\n");
        assert_eq!(detailed.stderr, before.stderr);
        assert!(!std::str::from_utf8(&detailed.stderr)
            .unwrap()
            .contains("runtime_phase_schema"));
    }
}

#[test]
fn repl_presents_deferred_query_without_running_its_predicate() {
    let out = repl_output(concat!(
        "<< \"query\"\n",
        "sample :: { reading:z }\n",
        "rows:#sample := #[sample { reading := 1z }]\n",
        "predicate(x:sample):b := = (/ .reading x 0z) 1q\n",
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

#[test]
fn effect_row_inspection_distinguishes_declarations_and_applications() {
    use crate::support::{canonical_flux, piped_output};

    let transcript = concat!(
        "<< \"act\"\n",
        "pass(plan:!{~e} z): !{~e} z := plan\n",
        ":sig pass\n",
        ":type &pass\n",
        ":type pass (act.pure 2z)\n",
        ":type @ &pass (act.pure 2z)\n",
        ":quit\n",
    );
    let output = piped_output(&mut canonical_flux(), transcript.as_bytes());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        output.status.success() && stderr.is_empty(),
        "{stderr}\n{stdout}"
    );
    let lines = stdout.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 4, "{stdout}");
    for declaration in &lines[..2] {
        assert!(
            declaration.ends_with("[action effects: {~e}] [action effect parameters: {1: ~e}]"),
            "{declaration}",
        );
    }
    assert_eq!(
        &lines[2..],
        ["!z [action effects: {}]", "!z [action effects: {}]"]
    );
}

#[test]
fn loaded_graph_preparation_preserves_module_bindings_and_authored_diagnostics() {
    use flux_lang::{
        modules,
        semantic::{Mode, Timings},
    };

    let dir = TempDir::with_script(
        "instrumenta-graph",
        "root.flx",
        "<< \"./dep.flx\" : dep\n!^ =>\n    ! print dep.answer\n",
    );
    dir.write("dep.flx", "answer : z := 42z\n>> (answer)\n");
    let root = dir.join("root.flx");
    let loaded = modules::load(&root).unwrap();
    let plain = loaded.prepare(Mode::Script).unwrap().run().unwrap();
    let timed = loaded
        .prepare_timed(Mode::Script, &mut Timings::default())
        .unwrap()
        .run()
        .unwrap();
    let embedded = flux_lang::run_path(&root).unwrap();
    assert_eq!(plain.stdout, "42\n");
    assert_eq!((timed.stdout, timed.status), (plain.stdout, plain.status));
    assert_eq!(embedded.stdout, "42\n");
    assert_eq!(embedded.status, 0);

    dir.write("dep.flx", "answer : z := \"wrong\"\n>> (answer)\n");
    let embedded_error = flux_lang::check_path(&root).unwrap_err().diagnostic();
    let cli = flux()
        .args(["check"])
        .arg(root)
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert!(!cli.status.success() && cli.stdout.is_empty(), "{cli:?}");
    let diagnostic = String::from_utf8(cli.stderr).unwrap();
    assert_eq!(diagnostic.trim_end(), embedded_error.trim_end());
    assert!(
        diagnostic.contains("dep.flx:1:") && !diagnostic.contains('\u{1b}'),
        "{diagnostic}"
    );
}
