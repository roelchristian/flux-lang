//! Render checked builtin metadata without a separate signature catalogue.
use crate::{
    builtins::{
        self, AlgebraInput, Availability, Builtin, Effect, Equality, Rule, Shape, SyntaxStatus,
    },
    core::operation::{CollectionFamily, ContextForm, ContextKind, ContextMethod},
    hir::CoreOp,
    types::{Prim, Type},
};
use std::{collections::BTreeSet, fmt::Write};

fn namespace(name: &str) -> Option<&str> {
    let (module, member) = name.split_once('.')?;
    builtins::module_items(module)?
        .any(|(local, _)| local == member)
        .then_some(module)
}

fn prelude(name: &str) -> bool {
    builtins::prelude_arity(name).is_some()
}

fn list() -> String {
    let mut names = BTreeSet::new();
    let mut recognized = BTreeSet::new();
    let mut historical: BTreeSet<_> = builtins::historical_function_spellings()
        .chain(builtins::retired_spellings())
        .collect();
    for info in builtins::REGISTRY {
        for name in std::iter::once(info.canonical)
            .chain(info.aliases.iter().copied())
            .filter(|name| prelude(name) || namespace(name).is_some())
        {
            match builtins::syntax_status(name) {
                Some(SyntaxStatus::Historical { .. }) => historical.insert(name),
                Some(SyntaxStatus::Unimplemented) => recognized.insert(name),
                _ => names.insert(name),
            };
        }
    }
    names.extend(
        builtins::FUNCTION_SYNTAX
            .iter()
            .map(|form| form.spelling)
            .filter(|spelling| builtins::syntax_status(spelling) == Some(SyntaxStatus::Canonical)),
    );
    format!(
        "Canonical builtins (query a name for details):\n{}\n\nHistorical spellings (migration only):\n{}\n\nRecognized, not implemented:\n{}",
        names.into_iter().collect::<Vec<_>>().join(" "),
        historical.into_iter().collect::<Vec<_>>().join(" "),
        recognized.into_iter().collect::<Vec<_>>().join(" "),
    )
}

fn namespace_documentation(name: &str) -> Option<String> {
    let mut members: Vec<_> = builtins::module_items(name)?.collect();
    members.sort_unstable();
    let mut out = format!("Namespace: {name}\nImport: << {name}\n");
    for (member, arity) in members {
        let qualified = format!("{name}.{member}");
        let info = builtins::lookup(&qualified).expect("documented namespace member");
        write!(&mut out, "{qualified}: arity {arity}").unwrap();
        match (info.availability, info.statistica_successor()) {
            (Availability::Recognized, Some(target)) => {
                write!(&mut out, " (recognized, not implemented; use {target})").unwrap();
            }
            (Availability::Recognized, None) => {
                out.push_str(" (recognized, not implemented)");
            }
            (Availability::Runtime, Some(target)) => {
                write!(&mut out, " (compatibility operation; prefer {target})").unwrap();
            }
            (Availability::Runtime, None) => {}
        }
        out.push('\n');
    }
    Some(out)
}

fn rule(info: &Builtin) -> &'static str {
    if info.math_signature().is_some() {
        return "checked mathematical operand and result signature";
    }
    if info.algebra_signature().is_some() {
        return "checked algebra operand and result signature";
    }
    match info.rule {
        Rule::Arithmetic if info.op == Some(CoreOp::Abs) => {
            "numeric operand; absolute value preserves the domain"
        }
        Rule::Arithmetic => "numeric operands; choose an admissible common domain",
        Rule::Division if info.op == Some(CoreOp::CheckedDiv) => {
            "exact numeric operands; checked result q^numerr"
        }
        Rule::Division => {
            "compatible numeric operands; exact scalars divide to q and real scalars to r"
        }
        Rule::IntegralArithmetic => "exact integral operands",
        Rule::Power => "numeric base, natural exponent n; preserve the base domain",
        Rule::Negation => "numeric operand; signed result for natural input",
        Rule::SquareRoot => {
            "numeric operand, approximate real result; a negative value fails at runtime"
        }
        Rule::Order => "orderable compatible values (ord)",
        Rule::Equality | Rule::StructuralEquality => "compatible equality-comparable values (eq)",
        Rule::ApproxEquality => "tolerance comparison",
        Rule::Boolean => "Boolean operand values",
        Rule::Cardinality => "sized value, natural count",
        Rule::Range => "scalar exact integer endpoints, inclusive ascending sequence",
        Rule::Apply if info.op == Some(CoreOp::ContextPure) => {
            "contextual injection; the checked result type supplies the outer constructor"
        }
        Rule::Apply if info.op == Some(CoreOp::ContextCollect) => {
            "optional, result, action or sequence items, collected into their checked context"
        }
        Rule::Apply if info.op == Some(CoreOp::ContextTraverse) => {
            "context-valued callback over a sequence; the checked context determines the traversal"
        }
        Rule::Apply => "checked callable applied to its argument or tuple of arguments",
        Rule::Map => "unary callback with input type matching the item, row or value",
        Rule::Filter => "Boolean mask or a predicate returning b; preserve source type",
        Rule::Group => "key callback returning a hashable type (hash)",
        Rule::Sort => "key callback returning an orderable type (ord); preserve source type",
        Rule::Concat => "compatible collection types; preserve order and duplicates",
        Rule::Household => "operation-specific operand and result types",
        Rule::Lookup => "index or key compatible with the collection; optional result",
        Rule::Fold => "callback checked against the accumulator and element types",
        Rule::Reduction => {
            "reduce checked elements (numeric, orderable or Boolean, depending on the operator)"
        }
        Rule::Statistics => "numerical sequence and operation-specific scalar parameters",
        Rule::Optional => "check presence or combine compatible optional values",
        Rule::Result => "operation-specific checked result, mapping or conversion",
        Rule::Table => {
            "checked row, table schema or nullable column types, depending on the operator"
        }
        Rule::Effect => "checked action or action constructor",
        Rule::Conversion if info.op == Some(CoreOp::StreamWindow) => {
            "natural width and stream[a]; return stream[[a]]"
        }
        Rule::Conversion => "explicit numeric conversion; domain errors are checked",
    }
}

fn function(inputs: impl DoubleEndedIterator<Item = Type>, result: Type) -> Type {
    inputs
        .rev()
        .fold(result, |out, arg| Type::Fun(Box::new(arg), Box::new(out)))
}

fn signatures(info: &Builtin, out: &mut String) {
    let domains = [Prim::N, Prim::Z, Prim::Q, Prim::D, Prim::R];
    let mut signatures = Vec::new();
    let mut push = |signature: Type| {
        if !signatures.contains(&signature) {
            signatures.push(signature);
        }
    };
    if let Some(sig) = info.math_signature() {
        for domain in domains.map(Type::Prim) {
            if let Some(result) = sig.output.instantiate(&domain) {
                push(function(
                    sig.inputs.iter().map(|input| {
                        input
                            .instantiate(&domain)
                            .expect("registered mathematical input")
                    }),
                    result,
                ));
            }
        }
        if info.distribution_grid() {
            let real = Type::Prim(Prim::R);
            let distribution = sig.inputs[0]
                .instantiate(&real)
                .expect("distribution input");
            for shape in [builtins::MathShape::Sequence, builtins::MathShape::Dense] {
                push(function(
                    [distribution.clone(), shape.wrap(real.clone())].into_iter(),
                    info.distribution_output(shape)
                        .expect("distribution grid output"),
                ));
            }
        }
        if sig.inputs.iter().any(|p| p.numeric_parameter()) {
            writeln!(
                out,
                "Constraint: generic operands share a domain satisfying num."
            )
            .unwrap();
        }
        if info.polynomial() {
            out.push_str(
                "Coefficients: strict sequences or rank-one dense arrays in ascending degree.\n",
            );
            if info.op == Some(CoreOp::PolyEval) {
                out.push_str("Points: scalar, sequence or dense array; evaluation preserves the point carrier and dense shape.\n");
            } else if info.op != Some(CoreOp::PolyDegree) {
                out.push_str("Coefficient outputs preserve the input carrier; two operands must use the same carrier.\n");
            }
        }
        if sig.inputs.iter().any(|p| info.statistical_series(*p)) {
            out.push_str("Samples: sequences or rank-one dense arrays in logical order.\n");
        }
    } else if let Some(sig) = info.algebra_signature() {
        for domain in domains.map(Type::Prim) {
            if let Some(result) = sig.output(&domain) {
                push(function(
                    sig.inputs.iter().map(|input| input.instantiate(&domain)),
                    result,
                ));
            }
        }
        if sig.inputs.contains(&AlgebraInput::DenseNumber) {
            writeln!(
                out,
                "Constraint: dense numeric operands share a domain satisfying num."
            )
            .unwrap();
        }
    }
    if !signatures.is_empty() {
        let label = if info.shape == Shape::Elementwise {
            "Scalar signature"
        } else {
            "Signature"
        };
        for signature in signatures {
            writeln!(out, "{label}: {signature}").unwrap();
        }
    }
}

/// Report semantic identities from the checked selectors. A surface spelling
/// can name a registered operation without itself being the HIR target.
fn operation_identity(info: &Builtin, out: &mut String) {
    let Some(op) = info.op else {
        return;
    };
    let form = ContextForm::evidence_form(op);
    if let Some(role) = form {
        writeln!(out, "Operation role: contextual {role:?}.").unwrap();
        let qualifier = if op.context_alias() {
            "Checked contextual dispatch"
        } else {
            "Checked contextual specializations"
        };
        let kernels: Vec<_> = ContextKind::OUTER
            .iter()
            .filter_map(|kind| {
                let kernel = op.contextual_kernel_for(*kind)?;
                Some(format!("{} -> {}", kind.label(), kernel_name(kernel)))
            })
            .collect();
        if !kernels.is_empty() {
            writeln!(out, "{qualifier}: {}.", kernels.join(", ")).unwrap();
        }
        if !op.context_alias() {
            writeln!(
                out,
                "Shared builtin identity: {op:?}, for other admitted types."
            )
            .unwrap();
        }
        out.push_str("Abstract constructors use checked contextual evidence.\n");
        if ContextMethod::from_form(role).is_some() {
            out.push_str("A registered nominal context may supply the checked method.\n");
        }
    } else {
        writeln!(out, "Builtin identity: {op:?}.").unwrap();
        if let Some(signature) = op.context_signature() {
            writeln!(
                out,
                "Context method: {:?} on {}.",
                signature.form,
                signature.kind.label(),
            )
            .unwrap();
        }
    }

    let kernels: Vec<_> = CollectionFamily::ALL
        .iter()
        .filter_map(|family| {
            let kernel = op.collection_kernel_for(*family)?;
            Some(format!("{} -> {}", family.label(), kernel_name(kernel)))
        })
        .collect();
    if !kernels.is_empty() {
        writeln!(out, "Collection specializations: {}.", kernels.join(", ")).unwrap();
    }

    let roles = info.tacit_operands();
    let ordinary_callbacks = (0..info.arity)
        .filter_map(|i| {
            Some(format!(
                "{} (arity {})",
                i + 1,
                info.ordinary_callback_arity(i)?
            ))
        })
        .collect::<Vec<_>>();
    if !ordinary_callbacks.is_empty() {
        writeln!(
            out,
            "Ordinary callback operands: {}.",
            ordinary_callbacks.join(", ")
        )
        .unwrap();
    }
    let callbacks = (0..info.arity)
        .filter_map(|i| Some(format!("{} (arity {})", i + 1, roles.callback_arity(i)?)))
        .collect::<Vec<_>>();
    if !callbacks.is_empty() {
        writeln!(out, "Tacit callback operands: {}.", callbacks.join(", ")).unwrap();
    }
    if roles.implicit_unary_source {
        out.push_str("Unary tacit bodies may omit the final source operand.\n");
    }
}

fn kernel_name(op: CoreOp) -> String {
    let builtin = builtins::for_operation(op).expect("checked kernel has registry metadata");
    if builtin.canonical.starts_with('<') {
        format!("{op:?} (internal)")
    } else {
        format!("`{}`", builtin.canonical)
    }
}

fn axis_qualifiers(name: &str, out: &mut String) {
    if name == ".:" {
        out.push_str("Attached .:#[COORDS] ARRAY lowers to arr.get and requires statically in-bounds literal coordinates.\n");
    }
    for form in crate::core::morphology::axis_forms(name) {
        if form.builtin == crate::core::applicatio::RANK_MAP {
            let maximum = crate::core::applicatio::MAX_ALIGNED_WIDTH;
            writeln!(out, "Attached rank form: 3 to {maximum} ranks, followed by one callback and one array per rank.").unwrap();
            continue;
        }
        let builtin = builtins::lookup(form.builtin).expect("admitted axis lowering is registered");
        let quantity = if form.exact {
            form.minimum.to_string()
        } else {
            format!("{} to {}", form.minimum, crate::core::shape::MAX_RANK)
        };
        writeln!(
            out,
            "Attached axis/rank form: {quantity} {} -> `{}` ({} written operands).",
            if form.exact && form.minimum == 1 {
                "literal"
            } else {
                "literals"
            },
            builtin.canonical,
            builtin.arity - 1,
        )
        .unwrap();
    }
}

/// Builtin help from the authoritative registry. Without a name, list public
/// spellings; with a canonical name or alias, describe the registered form.
/// Otherwise, list exports if the name identifies a built-in namespace.
/// Returns `None` for an unknown name. Does not parse or evaluate user code.
pub fn builtin_documentation(name: Option<&str>) -> Option<String> {
    let Some(name) = name else {
        return Some(list());
    };
    if let Some(form) = builtins::syntax_form(name) {
        let mut out = format!(
            "{name}\nFamily: function algebra\nNotes: {}\n",
            form.summary
        );
        if let Some((lowering, _)) = builtins::combinator(name) {
            writeln!(
                &mut out,
                "Identity: parser-lowered {lowering:?}; uses `{}` for checked application.",
                lowering.lowering_head(),
            )
            .unwrap();
        } else {
            out.push_str("Identity: tacit syntax lowering, not a builtin operation.\n");
        }
        if let Some(SyntaxStatus::Historical { replacement }) = builtins::syntax_status(name) {
            out.push_str("Availability: historical syntax only.\n");
            if let Some(replacement) = replacement {
                writeln!(&mut out, "Canonical spelling: {replacement}").unwrap();
            }
        }
        if let Some(arity) = form.arity {
            writeln!(&mut out, "Arity: {arity}").unwrap();
        } else {
            out.push_str("Arity: delimited branches.\n");
        }
        if let Some(signature) = form.signature {
            writeln!(
                &mut out,
                "Contexts: ordinary and tacit\nSignature: {signature}"
            )
            .unwrap();
            out.push_str(
                "Construction captures operands without invoking the resulting function.\n",
            );
        } else {
            out.push_str("Context: tacit only.\n");
        }
        return Some(out);
    }
    if let Some(builtin) = crate::parser::structural_update_builtin(name) {
        let (operation, operand) = if builtin.op == Some(CoreOp::RecOver) {
            ("transformation", "unary callback")
        } else {
            ("replacement", "replacement value")
        };
        let mut out = format!(
            "{name}\nForm: immutable structural {operation}; parser-lowered to `{}`.\nArity: {}\nOperands: attached named field path, {operand}, root record.\n",
            builtin.canonical, builtin.arity,
        );
        axis_qualifiers(name, &mut out);
        return Some(out);
    }
    let historical = builtins::concordia_replacement(name);
    let Some(info) = builtins::lookup(historical.unwrap_or(name)) else {
        if let Some((status, meaning)) = builtins::structural_syntax(name) {
            let mut out = format!("{name}\nForm: structural syntax, not a callable operator.\n");
            if let SyntaxStatus::Historical { replacement } = status {
                out.push_str("Availability: historical syntax only.\n");
                if let Some(replacement) = replacement {
                    writeln!(&mut out, "Canonical spelling: {replacement}").unwrap();
                }
            }
            writeln!(&mut out, "{meaning}").unwrap();
            return Some(out);
        }
        if !crate::core::morphology::axis_forms(name).is_empty() {
            let mut out = format!("{name}\nAxis-qualified operation syntax.\n");
            axis_qualifiers(name, &mut out);
            return Some(out);
        }
        return match builtins::syntax_status(name) {
            Some(SyntaxStatus::Retired) => Some(format!(
                "{name}\nAvailability: retired; no current callable meaning.\n"
            )),
            Some(SyntaxStatus::Reserved) => Some(format!(
                "{name}\nAvailability: reserved; no canonical callable meaning.\n"
            )),
            _ => namespace_documentation(name),
        };
    };
    let mut out = format!("{}\n", info.canonical);
    if name != info.canonical {
        writeln!(&mut out, "Requested alias: {name}").unwrap();
        if let Some(canonical) = historical {
            write!(
                &mut out,
                "Availability: historical syntax only; in Ordo, use `{canonical}`"
            )
            .unwrap();
            if let Some(module) = namespace(canonical) {
                write!(&mut out, " after importing `{module}`").unwrap();
            }
            out.push_str(".\n");
        }
        if historical.is_none() && !prelude(name) && namespace(name).is_none() {
            out.push_str("Visibility: this alias is for registry lookup only.\n");
        }
    }
    let namespaces: BTreeSet<_> = std::iter::once(info.canonical)
        .chain(info.aliases.iter().copied())
        .filter_map(namespace)
        .collect();
    let public_prelude = std::iter::once(info.canonical)
        .chain(info.aliases.iter().copied())
        .any(|name| prelude(name) && builtins::concordia_replacement(name).is_none());
    if !namespaces.is_empty() {
        writeln!(
            &mut out,
            "Namespace: {}",
            namespaces.into_iter().collect::<Vec<_>>().join(", ")
        )
        .unwrap();
    }
    if !info.aliases.is_empty() {
        writeln!(&mut out, "Aliases: {}", info.aliases.join(", ")).unwrap();
    }
    writeln!(&mut out, "Arity: {}", info.arity).unwrap();
    if info.availability == Availability::Recognized {
        out.push_str("Availability: recognized but not implemented.\n");
        if let Some(target) = info.statistica_successor() {
            writeln!(&mut out, "Use `{target}` from the `stat` namespace.").unwrap();
        }
        return Some(out);
    }
    operation_identity(info, &mut out);
    axis_qualifiers(name, &mut out);
    if let Some(target) = info.statistica_successor() {
        writeln!(
            &mut out,
            "Compatibility operation: prefer `{target}` in new source; check its operand and result contract before moving existing code."
        )
        .unwrap();
    }
    if public_prelude {
        if let Some(canonical) = historical {
            writeln!(
                &mut out,
                "Prelude: canonical spelling `{canonical}` is available without an import"
            )
            .unwrap();
        } else {
            out.push_str("Prelude: available without an import under its prelude spelling.\n");
            if let Some(module) = namespace(name).filter(|_| !prelude(name)) {
                writeln!(
                    &mut out,
                    "The requested qualified spelling requires importing `{module}`."
                )
                .unwrap();
            }
        }
    } else if namespace(info.canonical).is_none() && namespace(name).is_none() {
        writeln!(
            &mut out,
            "Visibility: registered syntax or internal spelling"
        )
        .unwrap();
    }
    let effect = match info.effect {
        Effect::Pure => "pure",
        Effect::ConstructAction => "constructs a suspended action",
        Effect::ExecuteAction => "executes an action in an effect context",
    };
    writeln!(&mut out, "Effect: {effect}\nType rule: {}.", rule(info)).unwrap();
    signatures(info, &mut out);
    match info.shape {
        Shape::Scalar => out.push_str("Lifting: no automatic elementwise lifting.\n"),
        Shape::Elementwise if info.arity == 1 => out.push_str(
            "Lifting: pointwise over one sequence or dense array level where the checked types permit it.\n",
        ),
        Shape::Elementwise => out.push_str("Lifting: pointwise where the checked types permit it. Pairwise sequences match lengths; dense arrays can broadcast on compatible trailing axes. Do not mix sequences and dense arrays.\n"),
        Shape::Reduction => out.push_str("Shape: reduction.\n"),
        Shape::Collection => out.push_str("Shape: collection-specific operation.\n"),
        Shape::Dependent => {}
    }
    match info.equality {
        Equality::NotRequired => {}
        Equality::Elementwise => out.push_str("Equality: elementwise.\n"),
        Equality::Structural => out.push_str("Equality: structural.\n"),
        Equality::Tolerance => out.push_str("Equality: tolerance-based.\n"),
    }
    if let Some((notes, example)) = info.documentation_notes() {
        writeln!(&mut out, "Notes: {notes}").unwrap();
        if let Some(example) = example {
            writeln!(&mut out, "Example:\n{example}").unwrap();
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_names_aliases_and_availability_follow_registry() {
        let catalogue = builtin_documentation(None).unwrap();
        let mut sections = catalogue.split("\n\n");
        let mut names = || {
            let section = sections.next().unwrap();
            section.lines().nth(1).unwrap().split_ascii_whitespace()
        };
        let active = names().collect::<BTreeSet<_>>();
        let historical = names().collect::<BTreeSet<_>>();
        let recognized = names().collect::<BTreeSet<_>>();
        assert!(active.is_disjoint(&historical) && active.is_disjoint(&recognized));
        assert!(historical.is_disjoint(&recognized));
        for info in builtins::REGISTRY {
            for name in std::iter::once(info.canonical).chain(info.aliases.iter().copied()) {
                let help = builtin_documentation(Some(name)).unwrap();
                assert_eq!(help.lines().next(), Some(info.canonical));
                assert!(help.contains(&format!("Arity: {}\n", info.arity)));
                if prelude(name) || namespace(name).is_some() {
                    let expected = if info.availability == Availability::Recognized {
                        assert!(help.contains("recognized but not implemented"));
                        assert!(!help.contains("available without an import"));
                        &recognized
                    } else if builtins::concordia_replacement(name).is_some() {
                        assert!(help.contains("historical syntax only"));
                        &historical
                    } else {
                        &active
                    };
                    assert!(expected.contains(name), "missing {name}");
                }
            }
        }
        for name in ["@?", "@{"] {
            assert!(historical.contains(name));
            assert!(builtin_documentation(Some(name))
                .unwrap()
                .contains("historical syntax only"));
        }
        assert!(active.contains("@*"));
        assert!(active.contains("stat.cor"));
        assert!(recognized.contains("stats.cor"));
        assert!(builtin_documentation(Some("not.a.builtin")).is_none());
        assert!(builtin_documentation(Some("cor"))
            .unwrap()
            .contains("Use `stat.cor` from the `stat` namespace."));
    }

    #[test]
    fn native_namespace_help_uses_the_visible_exports() {
        for (module, member) in [("lin", "solve"), ("stat", "avg"), ("num", "bisect")] {
            let help = builtin_documentation(Some(module)).unwrap();
            assert!(help.starts_with(&format!("Namespace: {module}\nImport: << {module}\n")));
            assert!(help.contains(&format!("{module}.{member}: arity ")));
            assert_eq!(
                help.lines().count() - 2,
                builtins::module_items(module).unwrap().count()
            );
        }
        let stat = builtin_documentation(Some("stat")).unwrap();
        assert!(stat.lines().any(|line| line == "stat.cor: arity 2"));
        assert!(stat.lines().any(|line| line == "stat.var: arity 1"));
        assert!(builtin_documentation(Some("stats"))
            .unwrap()
            .lines()
            .any(|line| line == "stats.cor: arity 2 (recognized, not implemented; use stat.cor)"));
        assert!(builtin_documentation(Some("unknown")).is_none());
        assert!(builtin_documentation(Some("stat.avg"))
            .unwrap()
            .starts_with("avg\n"));
    }

    #[test]
    fn statistical_help_separates_compatibility_from_canonical_operations() {
        for (name, successor) in [
            ("avg", "stat.mean"),
            ("stat.avg", "stat.mean"),
            ("stats.mean", "stat.mean"),
            ("med", "stat.median"),
            ("var", "stat.var"),
            ("sd", "stat.sd"),
            ("stat.pct", "stat.percentile"),
        ] {
            let help = builtin_documentation(Some(name)).unwrap();
            assert!(help.contains(&format!("Compatibility operation: prefer `{successor}`")));
            assert!(!builtin_documentation(Some(successor))
                .unwrap()
                .contains("Compatibility operation"));
        }
        for namespace in ["stats", "statistics"] {
            let help = builtin_documentation(Some(namespace)).unwrap();
            assert!(help.contains("cor: arity 2 (recognized, not implemented; use stat.cor)"));
            assert!(help.contains("mean: arity 1 (compatibility operation; prefer stat.mean)"));
        }
        assert!(builtin_documentation(Some("stats.cor"))
            .unwrap()
            .contains("Use `stat.cor` from the `stat` namespace."));
        assert!(builtin_documentation(Some("stat.mean"))
            .unwrap()
            .contains("Samples: sequences or rank-one dense arrays"));
    }

    #[test]
    fn arithmetic_help_reports_exact_domain_constraints() {
        assert!(builtin_documentation(Some("^"))
            .unwrap()
            .contains("natural exponent n"));
        assert!(builtin_documentation(Some("|"))
            .unwrap()
            .contains("absolute value preserves the domain"));
        assert!(builtin_documentation(Some("math.div"))
            .unwrap()
            .contains("exact numeric operands"));
        let old_sqrt = builtin_documentation(Some("^/")).unwrap();
        assert!(old_sqrt.contains("use `math.sqrt` after importing `math`"));
        assert!(crate::builtins::lookup("^/").is_none());
        for name in ["math.sqrt", "^/"] {
            assert!(!builtin_documentation(Some(name))
                .unwrap()
                .contains("available without an import"));
        }
    }

    #[test]
    fn documented_samples_pass_the_typed_frontend() {
        use crate::parser::parse;

        let mut checked = 0;
        for info in builtins::REGISTRY {
            let Some((_, Some(_))) = info.documentation_notes() else {
                continue;
            };
            let name = info.canonical;
            let help = builtin_documentation(Some(name)).unwrap();
            let (_, source) = help.split_once("\nExample:\n").expect("rendered example");
            let program =
                parse(source).unwrap_or_else(|error| panic!("{name} example: {error}\n{source}"));
            crate::semantic::prepare(&program, crate::semantic::Mode::Script)
                .unwrap_or_else(|error| panic!("{name} example: {error}\n{source}"));
            checked += 1;
        }
        assert!(checked >= 13, "registry examples must stay checkable");
    }

    #[test]
    fn documents_map_and_native_signatures() {
        let map = builtin_documentation(Some("@:")).unwrap();
        assert!(map.contains("~a->~b") && map.contains("dictionary") && map.contains("Example:"));

        let sine = builtin_documentation(Some("math.sin")).unwrap();
        assert!(sine.contains("Namespace: math"));
        assert!(sine.contains("Scalar signature: r->r"));
        assert!(sine.contains("radia") && sine.contains("Lifting: pointwise"));

        let solve = builtin_documentation(Some("lin.solve")).unwrap();
        assert!(solve.contains("array[n]->array[n]->array[q]^linerr"));
        assert!(solve.contains("array[r]->array[r]->array[r]^linerr"));
        assert!(solve.contains("square") && solve.contains("singular"));
    }
}
