//! Oeconomia: a paired, executable source-economy corpus.
use crate::support;

#[path = "oeconomia_composite.rs"]
mod composite;

#[path = "oeconomia_applicatio.rs"]
mod applicatio;
#[path = "oeconomia_probatio_v.rs"]
mod probatio_v;
#[path = "oeconomia_projection.rs"]
mod projection;

use flux_lang::{
    diagnostic::Category,
    hir::{self, ExprKind},
    lexer::lex_canonical,
    modules, parser,
    semantic::{self, Mode, Policy, Prepared},
    CancellationToken, FsInput, ResourceMetrics, RuntimeOptions,
};
use std::{
    collections::BTreeSet,
    fmt::Write as _,
    io::{self, Write as IoWrite},
    time::Instant,
};

struct Pair {
    name: &'static str,
    expanded: &'static str,
    canonical: &'static str,
    stdout: &'static str,
}

macro_rules! pair {
    ($name:literal, $stdout:literal) => {
        Pair {
            name: $name,
            expanded: include_str!(concat!(
                "../../benchmarks/oeconomia/",
                $name,
                "/expanded.flx"
            )),
            canonical: include_str!(concat!(
                "../../benchmarks/oeconomia/",
                $name,
                "/canonical.flx"
            )),
            stdout: $stdout,
        }
    };
}

const PAIRS: &[Pair] = &[
    pair!("arithmetic", "2485\n"),
    pair!("tensor", "([3], [5 7 9])\n"),
    pair!("relational", "([gold silver gold], [3 5 8])\n"),
    pair!("recursion", "(1, 720)\n"),
    pair!("contextual", "(?1 16, ?0, ?0)\n"),
    pair!("effect", "constructed\n4\n5\n6\n"),
    pair!("inclusive-scan", "[5 3 10]\n"),
    pair!("contraction", "([2 2], [58 64 139 154])\n"),
    pair!("record-bundle", "(Ada, 0b, 8, 5)\n"),
    pair!("lift", "constructed\nleft\nright\n5\n"),
    pair!("clause", "3\n"),
    pair!("symbol", "(7, ?1 5)\n"),
];

fn prepare(source: &parser::Program) -> Prepared<'_> {
    semantic::prepare(source, Mode::Script, Policy::TypedOnly).unwrap()
}

fn prepare_timed<'a>(
    name: &str,
    form: &str,
    program: &'a parser::Program,
) -> (Prepared<'a>, semantic::Timings) {
    let mut timings = semantic::Timings::default();
    let prepared = semantic::prepare_timed(program, Mode::Script, Policy::TypedOnly, &mut timings)
        .unwrap_or_else(|error| panic!("{name}/{form}: {error}"));
    (prepared, timings)
}

fn options(optimize: bool) -> RuntimeOptions {
    RuntimeOptions {
        optimize,
        ..RuntimeOptions::default()
    }
}

// Counters observe lowerings rather than define semantic identity.
struct SourceCosts {
    bytes: usize,
    parse_ns: u128,
    ast_nodes: usize,
    ast_lambdas: usize,
}

fn parse_measured(name: &str, form: &str, source: &str) -> (parser::Program, SourceCosts) {
    let start = Instant::now();
    let program = parser::parse(source).unwrap_or_else(|error| panic!("{name}/{form}: {error}"));
    let parse_ns = start.elapsed().as_nanos();
    let (ast_nodes, ast_lambdas) =
        program
            .identified_expressions()
            .fold((0, 0), |(nodes, lambdas), (_, expr)| {
                (
                    nodes + 1,
                    lambdas
                        + usize::from(matches!(
                            expr,
                            parser::Expr::Lambda(..) | parser::Expr::TypedLambda(..)
                        )),
                )
            });
    let costs = SourceCosts {
        bytes: source.len(),
        parse_ns,
        ast_nodes,
        ast_lambdas,
    };
    (program, costs)
}

#[test]
fn paired_sources_agree_in_checked_hir_and_both_execution_policies() {
    verify_pairs(PAIRS);
}

fn verify_pairs(pairs: &[Pair]) {
    println!("task,form,optimized,source_bytes,parse_ns,ast_nodes,ast_lambdas,resolve_ns,infer_ns,lower_and_validate_ns,hir_nodes,hir_calls,hir_closures,hir_evidence,work,peak_bytes,peak_frames");
    for pair in pairs {
        let (expanded, expanded_costs) = parse_measured(pair.name, "expanded", pair.expanded);
        let (canonical, canonical_costs) = parse_measured(pair.name, "canonical", pair.canonical);
        let (expanded, expanded_phases) = prepare_timed(pair.name, "expanded", &expanded);
        let (canonical, canonical_phases) = prepare_timed(pair.name, "canonical", &canonical);
        let entry = |program: &Prepared<'_>| {
            let hir = program.hir().unwrap();
            let node = &hir.arena[hir.entry.unwrap().0];
            (node.ty.clone(), node.table_schema.clone())
        };
        assert_eq!(entry(&expanded), entry(&canonical), "{}", pair.name);
        for (form, prepared, costs, phases) in [
            ("expanded", &expanded, expanded_costs, expanded_phases),
            ("canonical", &canonical, canonical_costs, canonical_phases),
        ] {
            let hir = prepared.hir().unwrap();
            hir::validate(hir).unwrap();
            let mut calls = 0;
            let mut closures = 0;
            let mut evidence = 0;
            for node in &hir.arena {
                calls += usize::from(matches!(node.kind, ExprKind::Call(..)));
                closures += usize::from(matches!(node.kind, ExprKind::Closure { .. }));
                evidence += usize::from(node.evidence.is_some());
            }
            let mut generic: Option<ResourceMetrics> = None;
            for optimize in [false, true] {
                let mut sink = Vec::new();
                let label = (pair.name, form, optimize);
                let (out, resources) = prepared
                    .run_with_host_resource_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut sink,
                        options(optimize),
                    )
                    .unwrap_or_else(|error| panic!("{label:?}: {error}"));
                assert_eq!(out.status, 0, "{label:?}");
                assert_eq!(sink, pair.stdout.as_bytes(), "{label:?}");
                assert_eq!(resources.output_bytes, sink.len() as u64, "{label:?}");
                if let Some(baseline) = generic {
                    assert_eq!(resources.work_units, baseline.work_units, "{label:?}");
                } else {
                    generic = Some(resources);
                }
                println!(
                    "{},{form},{optimize},{},{},{},{},{},{},{},{},{calls},{closures},{evidence},{},{},{}",
                    pair.name,
                    costs.bytes,
                    costs.parse_ns,
                    costs.ast_nodes,
                    costs.ast_lambdas,
                    phases.resolution.as_nanos(),
                    phases.inference.as_nanos(),
                    phases.elaboration.as_nanos(),
                    hir.arena.len(),
                    resources.work_units,
                    resources.tracked_peak_bytes,
                    resources.peak_frames
                );
            }
        }
    }
}

#[test]
fn representative_cli_routes_use_canonical_admission_and_the_same_effect_trace() {
    let pair = PAIRS.iter().find(|pair| pair.name == "effect").unwrap();
    let fixture =
        support::TempDir::with_script("flux-oeconomia-cli", "program.flx", pair.canonical);
    for (mode, expected) in [
        (Some("check"), ""),
        (Some("run-hir"), pair.stdout),
        (None, pair.stdout),
    ] {
        let mut command = support::script_command(fixture.path(), mode, "program.flx");
        support::configure_execution(&mut command, false, &[]);
        let result = command.output().unwrap();
        assert!(
            result.status.success(),
            "{mode:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(result.stdout, expected.as_bytes(), "{mode:?}");
    }
}

#[test]
fn paired_checked_declarations_preserve_selected_value_and_callable_contracts() {
    let fixture = support::TempDir::new("flux-oeconomia-inspection");
    let checked = |source: &str, declaration: &str| {
        // Fix the lexical owner across preparations when comparing nominal
        // contracts. Do not compare compiler-local numeric symbol IDs.
        let path = fixture.write("program.flx", source);
        let loaded = modules::load(path).unwrap();
        let inspection = semantic::inspect_session(&loaded).unwrap();
        let binding = inspection
            .bindings
            .iter()
            .find(|binding| binding.name == declaration)
            .unwrap();
        let symbol = binding.symbol.unwrap();
        (
            binding.kind.clone(),
            binding.signature.clone(),
            binding.row.clone(),
            inspection.action_effects(symbol).map(<[_]>::to_vec),
            inspection.action_effect_parameters(symbol).to_vec(),
        )
    };
    for (name, export) in [
        ("tensor", "totals"),
        ("relational", "report"),
        ("recursion", "fact"),
        ("effect", "pending"),
        ("inclusive-scan", "balances"),
        ("contraction", "out"),
        ("record-bundle", "updated"),
        ("lift", "pending"),
        ("clause", "size"),
    ] {
        let pair = PAIRS.iter().find(|pair| pair.name == name).unwrap();
        assert_eq!(
            checked(pair.expanded, export),
            checked(pair.canonical, export),
            "{name}: {export}"
        );
    }
}

#[test]
fn paired_checked_module_exports_retain_explicit_shape_and_effect_evidence() {
    let fixture = support::TempDir::new("flux-oeconomia-interfaces");
    let exported = |name, binding, unannotated, annotated| {
        let pair = PAIRS.iter().find(|pair| pair.name == name).unwrap();
        [pair.expanded, pair.canonical].map(|source| {
            // Exports must have complete signatures. Add a checked assertion
            // about the shared inferred value without changing corpus metrics.
            let source = source.replace(unannotated, annotated);
            let path = fixture.write("program.flx", format!(">> ({binding})\n{source}"));
            let interface = flux_lang::interface_path(path).unwrap();
            let member = &interface.exports[0];
            (
                member.member.kind.clone(),
                member.scheme.to_string(),
                member.shape_signature.clone(),
                member.action_effects.clone(),
            )
        })
    };
    let [expanded, canonical] = exported("tensor", "totals", "totals :=", "totals : [|z | 3] :=");
    assert!(expanded.2.is_some());
    assert_eq!(expanded, canonical);

    let [expanded, canonical] = exported(
        "effect",
        "show",
        ":!z := ! =>",
        ":!{console_output} z := ! =>",
    );
    assert_eq!(expanded.3.as_deref().unwrap(), ["console_output"]);
    assert_eq!(expanded, canonical);
}

#[test]
fn paired_contractions_preserve_mapping_failure_precedence_and_effect_prefix() {
    let template = r#"none : ?z := ?0
pair(a:z,b:z):z := ? (= b 3z) (?! none) (* a b)
reduce(a:z,b:z):z := :z (/ 1z 0z)
!^ =>
    ! print "started"
    ! print BODY
    ! print "unreachable"
"#;
    for (last, expected, authored) in [
        ("3z", "cannot unwrap ?0", "(?! none)"),
        ("4z", "division by zero", "(/ 1z 0z)"),
    ] {
        for spelling in [
            "reduce/pair [1z 1z 1z] [1z 2z LAST]",
            "@/ &reduce (@: (pair .1 .2) (*. [1z 1z 1z] [1z 2z LAST]))",
        ] {
            let source = template.replace("BODY", &spelling.replace("LAST", last));
            let parsed = parser::parse(&source).unwrap();
            let prepared = prepare(&parsed);
            for optimize in [false, true] {
                let mut sink = Vec::new();
                let error = prepared
                    .run_with_host_options(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut sink,
                        options(optimize),
                    )
                    .unwrap_err();
                assert_eq!(sink, b"started\n", "{spelling}");
                let detail = error.structured().unwrap();
                assert_eq!(detail.category, Category::RuntimeDomain, "{error}");
                assert!(detail.message.contains(expected), "{spelling}: {error}");
                let origin =
                    source.find(authored).unwrap()..source.find(authored).unwrap() + authored.len();
                assert!(
                    origin.contains(&detail.primary.start),
                    "{spelling}: {}",
                    error.diagnostic("pair.flx", &source)
                );
            }
        }
    }
}

#[test]
fn paired_effectful_programs_stop_before_effects_under_host_cancellation_or_work_cap() {
    let pair = PAIRS.iter().find(|pair| pair.name == "effect").unwrap();
    let token = CancellationToken::new();
    token.cancel();
    for source in [pair.expanded, pair.canonical] {
        let parsed = parser::parse(source).unwrap();
        let prepared = prepare(&parsed);
        for optimize in [false, true] {
            let mut sink = Vec::new();
            let error = prepared
                .run_with_host_cancellation(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut sink,
                    options(optimize),
                    &token,
                )
                .unwrap_err();
            assert_eq!(
                error.structured().unwrap().category,
                Category::RuntimeDomain
            );
            assert!(error.message.contains("execution cancelled"), "{error}");
            assert!(sink.is_empty());

            let mut limits = options(optimize);
            limits.resources.max_work = 1;
            let error = prepared
                .run_with_host_options(&mut FsInput, &mut std::io::empty(), &[], &mut sink, limits)
                .unwrap_err();
            assert_eq!(
                error.structured().unwrap().category,
                Category::RuntimeDomain
            );
            assert!(
                error.message.contains("execution limit exhausted"),
                "{error}"
            );
            assert!(sink.is_empty());
        }
    }
}

// Signal from a synchronous host callback instead of using a thread or a
// timeout. The first effect is complete, so cancellation must preserve it
// but prevent either of the pending action's effects.
struct CancelOnLine<'a> {
    token: &'a CancellationToken,
    bytes: Vec<u8>,
}

impl IoWrite for CancelOnLine<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        if self.bytes.ends_with(b"constructed\n") {
            self.token.cancel();
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn paired_effectful_programs_preserve_completed_effects_when_host_cancels() {
    let pair = PAIRS.iter().find(|pair| pair.name == "effect").unwrap();
    for source in [pair.expanded, pair.canonical] {
        let parsed = parser::parse(source).unwrap();
        let prepared = prepare(&parsed);
        let token = CancellationToken::new();
        let mut sink = CancelOnLine {
            token: &token,
            bytes: Vec::new(),
        };
        let error = prepared
            .run_with_host_cancellation(
                &mut FsInput,
                &mut io::empty(),
                &[],
                &mut sink,
                options(true),
                &token,
            )
            .unwrap_err();
        assert_eq!(
            error.structured().unwrap().category,
            Category::RuntimeDomain
        );
        assert!(error.message.contains("execution cancelled"), "{error}");
        assert_eq!(sink.bytes, b"constructed\n");
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Metrics {
    tokens: usize,
    depth: usize,
    bindings: usize,
    families: BTreeSet<&'static str>,
}

fn metrics(source: &str) -> Metrics {
    let tokens = lex_canonical(source).expect("canonical corpus lexes");
    let mut result = Metrics {
        tokens: tokens.len(),
        depth: 0,
        bindings: 0,
        families: BTreeSet::new(),
    };
    let mut stack = Vec::new();
    let mut first_on_line = 0;
    let mut marked_line = false;
    for (index, token) in tokens.iter().enumerate() {
        let current = token.text.as_str();
        if index > 0 && source[tokens[index - 1].end..token.start].contains('\n') {
            first_on_line = index;
            marked_line = false;
        }
        if stack.is_empty()
            && !marked_line
            && matches!(current, ":=" | "=>")
            && index > first_on_line
            && (tokens[first_on_line]
                .text
                .starts_with(|c: char| c.is_ascii_alphabetic())
                || tokens[first_on_line].text == "%%")
        {
            result.bindings += 1;
            marked_line = true;
        }
        match current {
            "(" => stack.push(")"),
            "[" | "[|" | "#[" => stack.push("]"),
            "{" | "{." | ".={" | ".@{" | ".{" | "#{" | "!{" | "!^{" | "?{" | "^{" | "&{" | "|{"
            | "|>{" | "|>>{" => {
                stack.push("}");
            }
            ")" | "]" | "}" => assert_eq!(stack.pop(), Some(current)),
            _ => (),
        }
        result.depth = result.depth.max(stack.len());

        let next = tokens.get(index + 1);
        let attached_bracket = next.is_some_and(|t| t.text == "[" && token.end == t.start);
        let family = match current {
            "[|" => Some("dense literal"),
            ";" => Some("comprehension"),
            "!^{" => Some("fallible action scope"),
            "!" if next.is_some_and(|t| t.text == "^" && token.end == t.start) => {
                Some("fallible action scope")
            }
            "|>" => Some("tacit pipeline"),
            "|>>" => Some("bind pipeline"),
            "*=:" | "*?:" => Some("shared-key join"),
            ">:" | "<:" | "=:" | "=." | "*=" | "*?" if attached_bracket => {
                Some("key qualification")
            }
            ".={" | ".@{" => Some("immutable edit bundle"),
            ".=" | ".@" if next.is_some_and(|t| t.text == "{" && token.end == t.start) => {
                Some("immutable edit bundle")
            }
            "+@" => Some("applicative lift"),
            "+" if next.is_some_and(|t| t.text == "@" && token.end == t.start) => {
                Some("applicative lift")
            }
            "%%" => Some("symbolic callable"),
            "?=" => Some("explicit match"),
            ":" if stack.is_empty() && tokens[first_on_line].text == "(" => Some("pattern clause"),
            "&" => Some("explicit reification"),
            "." => Some("tacit input"),
            "+/" | "@/" | "/:" | "*/" if attached_bracket => Some("axis qualification"),
            "+/" if next.is_some_and(|t| t.text == "*" && token.end == t.start) => {
                Some("mapped contraction")
            }
            "+\\" | "*\\" => Some("intrinsic inclusive scan"),
            "+" | "*" if next.is_some_and(|t| t.text == "\\" && token.end == t.start) => {
                Some("intrinsic inclusive scan")
            }
            "\\:" => Some("seeded scan"),
            "arr.fold" | "arr.contract" | "act.pure" | "act.lift2" => {
                Some("qualified library call")
            }
            "@" | "@@" | "@:" | "@::" | "@>>" => Some("higher-order application"),
            _ if current.starts_with('.') && current.len() > 2 && current[1..].contains('.') => {
                Some("projection path")
            }
            _ => None,
        };
        if let Some(family) = family {
            result.families.insert(family);
        }
    }
    assert!(stack.is_empty());
    result
}

#[test]
fn report_matches_authored_source() {
    let mut report = String::from(
        "| Task | Form | Tokens | Depth | Bindings | Construct families |\n\
         |---|---|---:|---:|---:|---|\n",
    );
    for pair in PAIRS {
        for (form, source) in [("Expanded", pair.expanded), ("Canonical", pair.canonical)] {
            let m = metrics(source);
            let families = m.families.into_iter().collect::<Vec<_>>().join(", ");
            writeln!(
                report,
                "| {} | {form} | {} | {} | {} | {families} |",
                pair.name, m.tokens, m.depth, m.bindings,
            )
            .unwrap();
        }
    }
    print!("{report}");
    assert_eq!(
        report,
        include_str!("../../benchmarks/oeconomia/report.md"),
        "update report.md from the generated table after reviewing the corpus edit"
    );
}

#[test]
fn metrics_ignore_comments_and_do_not_open_delimiters_in_literals() {
    let source =
        "value := .{key := [|[1z]]}\n--- ([ ordinary comment\n!^ =>\n    ! print \"( [ )\"\n";
    assert_eq!(
        metrics(source),
        Metrics {
            tokens: 17,
            depth: 3,
            bindings: 1,
            families: BTreeSet::from(["dense literal", "fallible action scope"]),
        }
    );
}
