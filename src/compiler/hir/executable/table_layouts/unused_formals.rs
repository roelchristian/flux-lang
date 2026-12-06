//! A checked table factory can omit an unused ordinary type carried only
//! through one of its optional formals. This does not change row evidence.
use super::*;
use crate::hir::{NativeKernelSite, TableSchema};

pub(super) fn optional_variable(ty: &Type) -> Option<u32> {
    let Type::Optional(item) = ty else {
        return None;
    };
    match item.as_ref() {
        Type::Var(variable) => Some(*variable),
        _ => None,
    }
}

pub(super) fn authored_absence(source: &HirProgram, argument: ExprId) -> bool {
    let node = source.node(argument);
    optional_variable(&node.ty).is_some()
        && matches!(&node.kind, ExprKind::Call(Target::Builtin(CoreOp::Absent), args) if args.is_empty())
        && NativeKernelSite::admit_generic_value_transport(
            ExecutionIr::from_prepared(source),
            argument,
        )
        .is_some()
}

pub(super) fn record(
    source: &HirProgram,
    scopes: &evidence_scope::EvidenceScopes,
    producers: &mut HashMap<ExprId, TableProducer<'_>>,
) {
    let mut candidates = HashSet::new();
    let mut formals = HashMap::new();
    for producer in producers
        .values_mut()
        .filter(|producer| !producer.closures.is_empty())
    {
        let def = producer.definition;
        for (&formal, ty) in def
            .formals
            .iter()
            .zip(formal_argument_types(&def.scheme.ty, def.formals.len()))
        {
            if let Some(variable) =
                optional_variable(ty).filter(|variable| def.scheme.vars.contains(variable))
            {
                candidates.insert(variable);
                formals.insert(formal, variable);
                producer.unused_formals.insert(variable);
            }
        }
    }
    if candidates.is_empty() {
        return;
    }

    // Checked arena children precede their parents. Carry only uses of
    // candidate types, including those inside nested callable bodies.
    let mut pending = HashMap::<ExprId, HashSet<u32>>::new();
    for (index, node) in source.arena.iter().enumerate() {
        let origin = ExprId(index);
        let mut used = pending.remove(&origin).unwrap_or_default();
        let mut record_type = |ty: &Type| {
            ty.visit(|part| {
                if let Type::Var(variable) = part {
                    if candidates.contains(variable) {
                        used.insert(*variable);
                    }
                }
            });
        };
        record_type(&node.ty);
        if let Some(signature) = &node.callee_type {
            record_type(signature);
        }
        if let Some(Operation::Numeric { result, .. }) = &node.evidence {
            record_type(result);
        }
        if let Some(layout) = node.table_schema.as_deref() {
            match layout {
                TableSchema::Named(fields) => fields.iter().for_each(|(_, ty)| record_type(ty)),
                TableSchema::Positional(items) => items.iter().for_each(&mut record_type),
            }
        }
        if let ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } = &node.kind {
            for step in steps {
                if let Step::Define(def) = step {
                    record_type(&def.scheme.ty);
                    for constraint in &def.scheme.constraints {
                        record_type(&constraint.ty);
                    }
                }
            }
        }
        if let ExprKind::Load(symbol) = node.kind {
            used.extend(formals.get(&symbol).copied());
        }
        if let Some(producer) = producers.get_mut(&origin) {
            producer
                .unused_formals
                .retain(|variable| !used.contains(variable));
        }
        if let Some(parent) = scopes.parents[index]
            .map(ExprId)
            .filter(|_| !used.is_empty())
        {
            pending.entry(parent).or_default().extend(used);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r#"<< df
blank:#.{note:s,id:z,seen:n} := #[]
defer(marker:?~unused, rows:#.{id:z,seen:~used, | ~r}):() -> #.{id:z,seen:~used,column:~a, | ~r} :=
    \unit -> df.extend .{column := []} rows
made:#.{note:s,id:z,seen:n,column:n} := @ (defer ?0 blank) ()
"#;

    #[test]
    fn an_unused_optional_formal_keeps_every_other_capture() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let def = source
            .groups
            .iter()
            .flatten()
            .find(|def| def.formals.len() == 2)
            .unwrap();
        let origin = def.body;
        let ExprKind::Closure { body, .. } = source.node(origin).kind else {
            unreachable!();
        };
        let mut formals = formal_argument_types(&def.scheme.ty, def.formals.len());
        let unused = optional_variable(formals.next().unwrap()).unwrap();
        let source_row = structural_table_row(formals.next().unwrap()).unwrap();
        let row_tail = source_row.tail.unwrap();
        let used = source_row
            .fields
            .iter()
            .find_map(|(_, ty)| match ty {
                Type::Var(id) => Some(*id),
                _ => None,
            })
            .unwrap();

        let bindings = captura::CapturaBindings::new(source, true);
        let scopes = evidence_scope::EvidenceScopes::derive(source, &bindings).unwrap();
        let inherited = scopes.inherited(body, true, true).unwrap();
        let type_capture = |variable| TypeEvidenceCapture {
            owner: origin,
            variable,
            kind: TypeEvidenceKind::Type,
        };
        let row_capture = TypeEvidenceCapture {
            owner: origin,
            variable: row_tail,
            kind: TypeEvidenceKind::Row,
        };
        assert!(!inherited.contains(&type_capture(unused)));
        assert!(inherited.contains(&type_capture(used)) && inherited.contains(&row_capture));

        let mut image = lower::complete_startup(ir).expect("only the unused type lacks a witness");
        verify::module(ir, &image).unwrap();
        let stage = image
            .functions
            .iter()
            .position(|function| function.origin == Origin::Anonymous(origin))
            .unwrap();
        for required in [type_capture(used), row_capture] {
            image.functions[stage].inherited = inherited
                .iter()
                .copied()
                .filter(|capture| *capture != required)
                .collect();
            assert!(verify::module(ir, &image).is_err());
        }
    }

    #[test]
    fn an_authored_read_keeps_the_optional_type_witness_required() {
        let text = SOURCE.replace(
            "    \\unit -> df.extend",
            "    =>\n        read := marker\n        \\unit -> df.extend",
        );
        let syntax = crate::parser::parse(&text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        assert!(lower::complete_startup(prepared.execution_ir()).is_none());
    }

    #[test]
    fn a_type_shared_with_the_result_is_retained_without_a_formal_read() {
        let text = SOURCE.replace("marker:?~unused", "marker:?~used");
        let syntax = crate::parser::parse(&text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let def = source
            .groups
            .iter()
            .flatten()
            .find(|def| def.formals.len() == 2)
            .unwrap();
        let ExprKind::Closure { body, .. } = source.node(def.body).kind else {
            unreachable!();
        };
        let input = formal_argument_types(&def.scheme.ty, def.formals.len())
            .next()
            .unwrap();
        let variable = optional_variable(input).unwrap();
        let bindings = captura::CapturaBindings::new(source, true);
        let scopes = evidence_scope::EvidenceScopes::derive(source, &bindings).unwrap();
        assert!(scopes
            .inherited(body, true, true)
            .unwrap()
            .contains(&TypeEvidenceCapture {
                owner: def.body,
                variable,
                kind: TypeEvidenceKind::Type,
            }));
        assert!(lower::complete_startup(prepared.execution_ir()).is_some());
    }
}
