//! Composite Oeconomia fixtures; use the original corpus's lexer and runner.
use super::{metrics, verify_pairs, Pair};
use std::fmt::Write as _;

macro_rules! composite_pair {
    ($name:literal) => {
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
            stdout: include_str!(concat!(
                "../../benchmarks/oeconomia/",
                $name,
                "/expected.stdout"
            )),
        }
    };
}

const COMPOSITE: &[Pair] = &[
    composite_pair!("composite-demand-control"),
    composite_pair!("composite-effect"),
    composite_pair!("composite-model"),
    composite_pair!("composite-reconciliation"),
    composite_pair!("composite-stream"),
    composite_pair!("composite-symbol-control"),
];

#[test]
fn composite_sources_agree_in_checked_hir_and_both_execution_policies() {
    verify_pairs(COMPOSITE);
}

// Phase markers are ordinary comments and are excluded by lex_canonical.
// They occur only between complete top-level constructs. Keep the source
// slices borrowed so the production metrics function measures authored text.
pub(super) fn phases(source: &str) -> Vec<(&str, &str)> {
    let mut result = Vec::new();
    let mut active = None;
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        if let Some(name) = line.strip_prefix("-- phase: ") {
            if let Some((previous, start)) = active {
                result.push((previous, &source[start..offset]));
            } else {
                assert!(source[..offset].trim().is_empty());
            }
            let name = name.trim_end();
            assert!(!name.is_empty());
            assert!(!result.iter().any(|(previous, _)| *previous == name));
            active = Some((name, offset + line.len()));
        }
        offset += line.len();
    }
    let (name, start) = active.expect("each fixture must have phase markers");
    result.push((name, &source[start..]));
    result
}

pub(super) fn token_characters(source: &str) -> usize {
    super::lex_canonical(source)
        .unwrap()
        .iter()
        .map(|token| source[token.start..token.end].chars().count())
        .sum()
}

#[test]
fn composite_report_and_phase_accounting() {
    let mut full = String::from(
        "| Task | Form | Tokens | Token characters | Depth | Bindings | Construct families |\n\
         |---|---|---:|---:|---:|---:|---|\n",
    );
    let mut phase_report = String::from(
        "| Task | Phase | Expanded | Canonical | Saved |\n\
         |---|---|---:|---:|---:|\n",
    );
    let mut summary = String::from(
        "| Task | Expanded | Canonical | Saved | Bridge E | Bridge C |\n\
         |---|---:|---:|---:|---:|---:|\n",
    );
    let mut total = [0; 4];
    for pair in COMPOSITE {
        let sources = [pair.expanded, pair.canonical];
        let totals = sources.map(|source| metrics(source).tokens);
        for (form, source) in [("Expanded", pair.expanded), ("Canonical", pair.canonical)] {
            let m = metrics(source);
            let families = m.families.into_iter().collect::<Vec<_>>().join(", ");
            writeln!(
                full,
                "| {} | {form} | {} | {} | {} | {} | {families} |",
                pair.name,
                m.tokens,
                token_characters(source),
                m.depth,
                m.bindings
            )
            .unwrap();
        }
        let [expanded, canonical] = sources.map(phases);
        assert_eq!(expanded.len(), canonical.len(), "{}", pair.name);
        let mut accounted = [0usize; 2];
        let mut bridges = [0usize; 2];
        for ((e_name, e_src), (c_name, c_src)) in expanded.iter().zip(&canonical) {
            assert_eq!(e_name, c_name, "{}", pair.name);
            let e = metrics(e_src).tokens;
            let c = metrics(c_src).tokens;
            accounted[0] += e;
            accounted[1] += c;
            if e_name.starts_with("bridge-") {
                bridges[0] += e;
                bridges[1] += c;
            }
            // The inputs are deliberately identical in both forms.
            if *e_name == "inputs" {
                assert_eq!(e_src, c_src, "{}: input drift", pair.name);
            }
            writeln!(
                phase_report,
                "| {} | {e_name} | {e} | {c} | {} |",
                pair.name,
                e as i64 - c as i64
            )
            .unwrap();
        }
        assert_eq!(accounted, totals, "{}: phase token drift", pair.name);
        for (target, value) in total.iter_mut().zip(totals.into_iter().chain(bridges)) {
            *target += value;
        }
        writeln!(
            summary,
            "| {} | {} | {} | {} | {} | {} |",
            pair.name,
            totals[0],
            totals[1],
            totals[0] as i64 - totals[1] as i64,
            bridges[0],
            bridges[1]
        )
        .unwrap();
    }
    let [e, c, be, bc] = total;
    writeln!(
        summary,
        "| **Total** | {e} | {c} | {} | {be} | {bc} |",
        e as i64 - c as i64
    )
    .unwrap();
    let report = format!("{full}\n{phase_report}\n{summary}");
    print!("{report}");
    assert_eq!(
        report,
        include_str!("../../benchmarks/oeconomia/composite-report.md"),
        "update composite-report.md from the generated table after reviewing the corpus edit"
    );
}

#[test]
fn symbolic_names_are_one_token_each_in_this_control() {
    let pair = COMPOSITE
        .iter()
        .find(|pair| pair.name == "composite-symbol-control")
        .unwrap();
    let e = metrics(pair.expanded);
    let c = metrics(pair.canonical);
    assert_eq!(e.tokens, c.tokens);
    assert_eq!(e.depth, c.depth);
    assert_eq!(e.bindings, c.bindings);
    assert!(c.families.contains("symbolic callable"));
    assert!(!e.families.contains("symbolic callable"));
    assert!(token_characters(pair.canonical) < token_characters(pair.expanded));
}

#[test]
fn demanding_the_bad_stream_branch_is_a_real_failure() {
    let pair = COMPOSITE
        .iter()
        .find(|pair| pair.name == "composite-demand-control")
        .unwrap();
    for (form, source) in [("expanded", pair.expanded), ("canonical", pair.canonical)] {
        let marker = "    ! print (stream.collect zero)";
        assert!(source.contains(marker));
        let forced = source.replace(marker, "    ! print (stream.collect ([: 1n bad_plan))");
        let parsed = super::parser::parse(&forced).unwrap();
        let prepared = super::prepare(&parsed);
        super::hir::validate(prepared.hir().unwrap()).unwrap();
        for optimize in [false, true] {
            let mut sink = Vec::new();
            let error = prepared
                .run_with_host_resource_metrics(
                    &mut super::FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut sink,
                    super::options(optimize),
                )
                .unwrap_err();
            assert_eq!(
                error.structured().unwrap().category,
                super::Category::RuntimeDomain
            );
            assert!(error.message.contains("zero"), "{form}/{optimize}: {error}");
            assert_eq!(sink, b"constructed\n[8 9 10]\n[8 9]\n", "{form}/{optimize}");
        }
    }
}
