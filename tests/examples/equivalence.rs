//! Compact spellings preserve checked contracts, effects and failure precedence.
use crate::support;

use flux_lang::{
    diagnostic::Category,
    hir, modules, parser,
    semantic::{self, Mode, Prepared},
    CancellationToken, FsInput, RuntimeOptions,
};
use std::io::{self, Write as IoWrite};

struct Pair {
    name: &'static str,
    expanded: &'static str,
    canonical: &'static str,
    stdout: &'static str,
}

const PAIRS: &[Pair] = &[
    Pair {
        name: "tensor",
        expanded: r#"<< "arr"
values := [1z 2z 3z 4z 5z 6z]
matrix := #* [2n 3n] values
totals := arr.fold 1n &+ 0z matrix
!^ =>
    ! print (#. totals, ,. totals)
"#,
        canonical: r#"totals := +/[1] [|[1z 2z 3z] [4z 5z 6z]]
!^ =>
    ! print (#. totals, ,. totals)
"#,
        stdout: "([3], [5 7 9])\n",
    },
    Pair {
        name: "relational",
        expanded: r#"ledger := #[.{id := 1z, amount := 8z} .{id := 2z, amount := 5z} .{id := 1z, amount := 3z}]
accounts := #[.{id := 2z, name := "silver"} .{id := 1z, name := "gold"}]
joined := *= &.id &.id ledger accounts
amount(row:(.{id:z, amount:z}, .{id:z, name:s})):z := .amount (.1 row)
name(row:(.{id:z, amount:z}, .{id:z, name:s})):s := .name (.2 row)
report := >: &amount joined
!^ =>
    ! print (@: &name report, @: &amount report)
"#,
        canonical: r#"ledger := #[.{id := 1z, amount := 8z} .{id := 2z, amount := 5z} .{id := 1z, amount := 3z}]
accounts := #[.{id := 2z, name := "silver"} .{id := 1z, name := "gold"}]
report := |> =>
    ledger
    *=[.id] accounts
    >:[.1.amount]
!^ =>
    ! print (@: .2.name report, @: .1.amount report)
"#,
        stdout: "([gold silver gold], [3 5 8])\n",
    },
    Pair {
        name: "effect",
        expanded: r#"<< "act"
start := act.pure 4z
show(x:z):!z := ! =>
    done := ! print x
    + x 1z
pending := @>> &show (@>> &show start)
!^ =>
    ! print "constructed"
    ! print (! pending)
"#,
        canonical: r#"<< act
show(x:z):!z := ! =>
    done := ! print x
    + x 1z
pending := |>> =>
    act.pure 4z
    show
    show
!^ =>
    ! print "constructed"
    ! print (! pending)
"#,
        stdout: "constructed\n4\n5\n6\n",
    },
    Pair {
        name: "inclusive-scan",
        expanded: r#"amounts := [5z -2z 7z]
balances := :] 1n (\: &+ 0z amounts)
!^ =>
    ! print balances
"#,
        canonical: r#"balances := +\ [5z -2z 7z]
!^ =>
    ! print balances
"#,
        stdout: "[5 3 10]\n",
    },
    Pair {
        name: "contraction",
        expanded: r#"<< arr
a := [|[1z 2z 3z] [4z 5z 6z]]
b := [|[7z 8z] [9z 10z] [11z 12z]]
out := arr.contract [2n] [1n] a b
!^ =>
    ! print (#. out, ,. out)
"#,
        canonical: r#"a := [|[1z 2z 3z] [4z 5z 6z]]
b := [|[7z 8z] [9z 10z] [11z 12z]]
out := +/*[2 1] a b
!^ =>
    ! print (#. out, ,. out)
"#,
        stdout: "([2 2], [58 64 139 154])\n",
    },
    Pair {
        name: "record-bundle",
        expanded: r#"original := .{customer := .{name := "Ada", active := 1b}, amount := 5z}
closed := .= .customer.active 0b original
updated := .= .amount 8z closed
!^ =>
    ! print (.customer.name updated, .customer.active updated, .amount updated, .amount original)
"#,
        canonical: r#"original := .{customer := .{name := "Ada", active := 1b}, amount := 5z}
updated := .={customer.active := 0b, amount := 8z} original
!^ =>
    ! print (.customer.name updated, .customer.active updated, .amount updated, .amount original)
"#,
        stdout: "(Ada, 0b, 8, 5)\n",
    },
];

fn prepare(source: &parser::Program) -> Prepared<'_> {
    semantic::prepare(source, Mode::Script).unwrap()
}

fn options(optimize: bool) -> RuntimeOptions {
    RuntimeOptions {
        optimize,
        ..RuntimeOptions::default()
    }
}

#[test]
fn compact_and_expanded_sources_preserve_checked_hir_and_execution() {
    for pair in PAIRS {
        let expanded = parser::parse(pair.expanded).unwrap();
        let canonical = parser::parse(pair.canonical).unwrap();
        let expanded = prepare(&expanded);
        let canonical = prepare(&canonical);
        let entry = |program: &Prepared<'_>| {
            let hir = program.hir();
            let node = &hir.arena[hir.entry.unwrap().0];
            (node.ty.clone(), node.table_schema.clone())
        };
        assert_eq!(entry(&expanded), entry(&canonical), "{}", pair.name);
        for (form, prepared) in [("expanded", &expanded), ("compact", &canonical)] {
            hir::validate(prepared.hir()).unwrap();
            let mut generic = None;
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
                if let Some(work) = generic {
                    assert_eq!(resources.work_units, work, "{label:?}");
                } else {
                    generic = Some(resources.work_units);
                }
            }
        }
    }
}

#[test]
fn representative_cli_routes_use_canonical_admission_and_the_same_effect_trace() {
    let pair = PAIRS.iter().find(|pair| pair.name == "effect").unwrap();
    let fixture =
        support::TempDir::with_script("flux-equivalence-cli", "program.flx", pair.canonical);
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
    let fixture = support::TempDir::new("flux-equivalence-inspection");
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
        ("effect", "pending"),
        ("inclusive-scan", "balances"),
        ("contraction", "out"),
        ("record-bundle", "updated"),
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
    let fixture = support::TempDir::new("flux-equivalence-interfaces");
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
