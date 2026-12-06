//! An empty extension may retain an ordinary type variable as table
//! metadata. Its source still needs an independently witnessed layout.
use super::super::kernel_call::tabular_transport::{structural_table_row, EmptyExtension};
use super::empty_producer::{checked_arguments, EmptyProducerProof};
use super::native_prefix::remaining_type;
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct EmptyExtensions {
    producers: HashSet<ExprId>,
    calls: HashMap<ExprId, ExprId>,
    values: HashSet<ExprId>,
    rejected: HashSet<ExprId>,
}

impl EmptyExtensions {
    pub(super) fn derive(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
        definitions: &[&Definition],
        aliases: &HashMap<ExprId, Vec<ExprId>>,
        empty: &mut EmptyProducerProof<'_>,
    ) -> Self {
        let ir = ExecutionIr::from_prepared(source);
        let producers: HashMap<_, _> = definitions
            .iter()
            .filter_map(|&def| {
                prove_producer(ir, bindings, scopes, empty, def).map(|proof| (def.body, proof))
            })
            .collect();
        if producers.is_empty() {
            return Self::default();
        }
        let mut result = Self {
            producers: producers.values().map(|proof| proof.origin).collect(),
            ..Self::default()
        };
        let bindings_with_values: HashSet<_> = definitions
            .iter()
            .filter_map(|def| {
                (def.formals.is_empty()
                    && def.scheme.vars.is_empty()
                    && def.scheme.row_lacks.is_empty()
                    && def.scheme.constraints.is_empty()
                    && def.scheme.ty == source.node(def.body).ty)
                    .then_some(def.body)
            })
            .collect();
        let mut values = Vec::new();
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            let symbol = match &node.kind {
                ExprKind::Call(Target::Symbol(symbol), _)
                | ExprKind::Reference(Target::Symbol(symbol)) => *symbol,
                _ => continue,
            };
            let Some(producer) = bindings.callable_body(symbol) else {
                continue;
            };
            let Some(proof) = producers.get(&producer) else {
                continue;
            };
            let def = proof.definition;
            match &node.kind {
                ExprKind::Call(_, args) if args.len() == def.formals.len() => {
                    if proof.contextual {
                        if !checked_arguments(source, scopes, origin, &def.scheme.ty, args)
                            || !scopes.witnessed_native_operand(origin, &node.ty)
                        {
                            result.rejected.insert(origin);
                        }
                        continue;
                    }
                    let Some(symbolic) =
                        prove_call(source, scopes, origin, def, &proof.extension, args)
                    else {
                        result.rejected.insert(origin);
                        continue;
                    };
                    result.calls.insert(origin, proof.origin);
                    if symbolic {
                        values.push(origin);
                    }
                }
                _ if node.ty.find_map(Type::variable_id).is_some() => {
                    result.rejected.insert(origin);
                }
                _ => {}
            }
        }
        while let Some(origin) = values.pop() {
            if !result.values.insert(origin) {
                continue;
            }
            if let Some(reads) = aliases.get(&origin) {
                values.extend(reads);
            }
            if !bindings_with_values.contains(&origin)
                && scopes.parents[origin.0].is_some_and(|parent| {
                    !matches!(&source.arena[parent].kind,
                        ExprKind::Call(Target::Builtin(CoreOp::TableSchemaInfo | CoreOp::TableDescribeInfo | CoreOp::Count), args)
                            if args.as_slice() == [origin])
                })
            {
                result.rejected.insert(origin);
            }
        }
        result
    }

    pub(super) fn owns(&self, origin: ExprId) -> bool {
        self.producers.contains(&origin)
    }

    pub(super) fn retains(&self, origin: ExprId) -> bool {
        self.values.contains(&origin)
    }

    pub(super) fn rejects(&self, origin: ExprId) -> bool {
        self.rejected.contains(&origin)
    }

    pub(super) fn returned(&self, origin: ExprId) -> Option<ExprId> {
        self.calls.get(&origin).copied()
    }
}

struct ExtensionProducer<'a> {
    definition: &'a Definition,
    origin: ExprId,
    extension: EmptyExtension<'a>,
    contextual: bool,
}

fn prove_producer<'a>(
    ir: ExecutionIr<'a>,
    bindings: &captura::CapturaBindings,
    scopes: &evidence_scope::EvidenceScopes,
    empty: &mut EmptyProducerProof<'_>,
    def: &'a Definition,
) -> Option<ExtensionProducer<'a>> {
    if def.formals.is_empty()
        || !def.scheme.constraints.is_empty()
        || ir.program().shape_contracts(def.symbol).is_some()
    {
        return None;
    }
    let source = ir.program();
    let (body, arity, contextual) = match &source.node(def.body).kind {
        ExprKind::Closure { body, formals }
            if checked_returned_row_signature(source, def).is_some() =>
        {
            (*body, def.formals.len() + formals.len(), true)
        }
        _ => (def.body, def.formals.len(), false),
    };
    let origin = extension_origin(source, bindings, body)?;
    // A local alias may return this activation's authored extension. A
    // separately published table cannot acquire this activation's layout.
    if !std::iter::successors(Some(origin), |id| scopes.parents[id.0].map(ExprId))
        .any(|ancestor| ancestor == body)
    {
        return None;
    }
    let proof = EmptyExtension::at(ir, origin)?;
    let row = structural_table_row(proof.output)?;
    let vacancy = |variable| {
        def.scheme.vars.contains(&variable)
            && row
                .fields
                .iter()
                .any(|(name, _)| proof.vacant_variable(name) == Some(variable))
    };
    let evidence = ResidualRowEvidence {
        definition: None,
        lexical: Some((scopes, origin)),
    };
    if !equivalent_type(remaining_type(&def.scheme.ty, arity)?, proof.output)
        || !row.fields.iter().any(|(name, _)| {
            proof
                .vacant_variable(name)
                .is_some_and(|id| !scopes.formal_type(origin, id) && vacancy(id))
        })
        || !evidence.proves_types(&[proof.columns_type, proof.input], proof.output, vacancy)
        || !empty.prove_columns(proof.columns)
    {
        return None;
    }
    empty.admit_columns(proof.columns);
    Some(ExtensionProducer {
        definition: def,
        origin,
        extension: proof,
        contextual,
    })
}

fn extension_origin(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    mut origin: ExprId,
) -> Option<ExprId> {
    for _ in 0..32 {
        let node = source.node(origin);
        let next = match &node.kind {
            ExprKind::Call(Target::Builtin(CoreOp::Extend), _) => return Some(origin),
            ExprKind::Block {
                suspended: false,
                tail: Some(next),
                ..
            } => *next,
            ExprKind::Load(symbol) => bindings.immutable_value(*symbol)?,
            _ => return None,
        };
        if !equivalent_type(&source.node(next).ty, &node.ty) {
            return None;
        }
        origin = next;
    }
    None
}

/// Return whether the exact direct call leaves a vacant type unwitnessed.
fn prove_call(
    source: &HirProgram,
    scopes: &evidence_scope::EvidenceScopes,
    origin: ExprId,
    def: &Definition,
    proof: &EmptyExtension<'_>,
    args: &[ExprId],
) -> Option<bool> {
    let node = source.node(origin);
    if node.table_schema != source.instance_schema(&node.ty)
        || !checked_arguments(source, scopes, origin, &def.scheme.ty, args)
    {
        return None;
    }
    let witnessed = |ty: &Type| scopes.witnessed_native_operand(origin, ty);
    let output = structural_table_row(&node.ty)?;
    (output.tail.is_none_or(|tail| {
        scopes.row_exclusions(origin, tail).is_some_and(|excluded| {
            output
                .fields
                .iter()
                .all(|(name, _)| excluded.contains(name))
        })
    }) && proof.covers_result_fields(output, witnessed))
    .then(|| !witnessed(&node.ty))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::{KernelFamily, TableSchema};

    const SOURCE: &str = r#"<< df
grow(rows:#.{id:z, | ~r}):#.{id:z,x:~a,y:~a,z:~b, | ~r} := df.extend .{y := [], z := [], x := []} rows
other(rows:#.{id:z, | ~r}):#.{id:z,x:~a,y:~a,z:~b, | ~r} := df.extend .{y := [], z := [], x := []} rows
empty:#.{tag:s,id:z} := #[]
kept := grow empty
alias := kept
total := # alias
"#;

    fn scopes(source: &HirProgram) -> evidence_scope::EvidenceScopes {
        evidence_scope::EvidenceScopes::derive(source, &captura::CapturaBindings::new(source, true))
            .unwrap()
    }

    #[test]
    fn empty_extension_returns_require_the_exact_checked_producer() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let definitions: Vec<_> = source.groups.iter().flatten().collect();
        let grow = definitions[0].body;
        let other = definitions[1].body;
        let retained = definitions[3].body;
        let alias = definitions[4].body;
        let total = definitions[5].body;
        let proof = scopes(source);
        assert!(proof.empty_extension_origin(grow));
        assert_eq!(proof.empty_extension_return(retained), Some(grow));
        assert!(proof.local_value(alias) && !proof.rejects_empty_extension_use(alias));
        assert!(proof.empty_extension_count(ir, total).is_some());
        let mut image =
            lower::complete_startup(ir).expect("checked named producer and eager alias");
        verify::module(ir, &image).unwrap();
        let call = image
            .sites
            .iter()
            .position(|call| call.empty_extension_return == Some(grow))
            .unwrap();
        for forged in [None, Some(other)] {
            image.sites[call].empty_extension_return = forged;
            assert!(verify::module(ir, &image).is_err());
        }

        let mut forged = source.clone();
        let ExprKind::Call(_, args) = &mut forged.arena[total.0].kind else {
            unreachable!();
        };
        args[0] = definitions[2].body;
        assert!(proof
            .empty_extension_count(ExecutionIr::from_prepared(&forged), total)
            .is_none());
    }

    #[test]
    fn empty_extension_needs_literal_columns_and_checked_exclusions() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let mut forged = source.clone();
        let grow = forged.groups.iter_mut().flatten().next().unwrap();
        let origin = grow.body;
        let row = grow.scheme.row_lacks.values_mut().next().unwrap();
        assert!(row.remove("x"));
        assert!(!scopes(&forged).empty_extension_origin(origin));

        let mut forged = source.clone();
        let ExprKind::Call(_, args) = &source.node(origin).kind else {
            unreachable!();
        };
        let ExprKind::Record(fields) = &source.node(args[0]).kind else {
            unreachable!();
        };
        forged.arena[fields[0].1 .0].kind = source.node(args[1]).kind.clone();
        assert!(!scopes(&forged).empty_extension_origin(origin));

        let mut forged = source.clone();
        forged.arena[origin.0].table_schema =
            Some(std::rc::Rc::new(TableSchema::Named(Vec::new())));
        assert!(EmptyExtension::at(ExecutionIr::from_prepared(&forged), origin).is_none());
    }

    #[test]
    fn open_and_closed_empty_extension_producers_keep_the_live_layout_guard() {
        let closed = SOURCE
            .replace(", | ~r", "")
            .replace("empty:#.{tag:s,id:z}", "empty:#.{id:z}");
        for text in [SOURCE, closed.as_str()] {
            let syntax = crate::parser::parse(text).unwrap();
            let prepared =
                crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            let ir = prepared.execution_ir();
            let grow = ir.program().groups.iter().flatten().next().unwrap().body;
            let mut image = lower::complete_startup(ir).expect("certified empty extension");
            verify::module(ir, &image).unwrap();
            let (call, mut kernel) = image
                .sites
                .iter_mut()
                .find_map(|call| match call.callee {
                    Callee::Native(kernel) if kernel.origin == grow => Some((call, kernel)),
                    _ => None,
                })
                .unwrap();
            assert_eq!(kernel.family, KernelFamily::EmptyExtension);
            kernel.family = KernelFamily::Leaf;
            call.callee = Callee::Native(kernel);
            assert!(verify::module(ir, &image).is_err());
        }
    }

    #[test]
    fn unresolved_empty_extension_proof_does_not_authorize_an_indirect_call() {
        let text = SOURCE.replace("kept := grow empty", "kept := @ &grow empty");
        let syntax = crate::parser::parse(&text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let reference = source
            .arena
            .iter()
            .position(|node| matches!(node.kind, ExprKind::Reference(Target::Symbol(_))))
            .map(ExprId)
            .unwrap();
        assert!(scopes(source).rejects_empty_extension_use(reference));
        assert!(lower::complete_startup(prepared.execution_ir()).is_none());
    }
}
