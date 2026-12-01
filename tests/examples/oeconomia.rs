//! Oeconomia: a paired, executable source-economy corpus.
use crate::support;

use flux_lang::lexer::lex_canonical;
use std::collections::BTreeSet;
use std::fmt::Write as _;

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

#[test]
fn paired_sources_agree_in_checked_hir_and_both_execution_policies() {
    for pair in PAIRS {
        for (form, source) in [("expanded", pair.expanded), ("canonical", pair.canonical)] {
            let fixture = support::TempDir::with_script("flux-oeconomia", "program.flx", source);
            for (mode, generic, expected) in [
                (Some("check"), false, ""),
                (Some("run-hir"), false, pair.stdout),
                (None, false, pair.stdout),
                (None, true, pair.stdout),
            ] {
                let mut command = support::canonical_flux();
                support::configure_execution(&mut command, generic, &[]);
                let out = command
                    .current_dir(fixture.path())
                    .args(mode)
                    .arg("program.flx")
                    .output()
                    .unwrap();
                let label = (pair.name, form, mode, generic);
                assert!(
                    out.status.success(),
                    "{label:?}: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
                assert_eq!(String::from_utf8_lossy(&out.stdout), expected, "{label:?}");
            }
        }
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
