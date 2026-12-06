//! Recover authored table producers whose unresolved columns contain no
//! payloads, and verify the uses of those checked layouts.
use super::super::kernel_call::tabular_transport::{
    structural_table_row, EmptyExtension, TableMaterializer,
};
use super::native_prefix::remaining_type;
use super::table_operand::{checked_arguments, TableOperandProof};
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct TableLayouts {
    extensions: HashSet<ExprId>,
    materializers: HashMap<ExprId, TableValueKind>,
    extension_returns: HashMap<ExprId, ExprId>,
    materializer_returns: HashMap<ExprId, ExprId>,
    values: HashMap<ExprId, TableValueKind>,
    rejected: HashSet<ExprId>,
}

impl TableLayouts {
    pub(super) fn derive(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
        definitions: &[&Definition],
        aliases: &HashMap<ExprId, Vec<ExprId>>,
        operands: &mut TableOperandProof<'_>,
    ) -> Self {
        let ir = ExecutionIr::from_prepared(source);
        let producers: HashMap<_, _> = definitions
            .iter()
            .filter_map(|&def| {
                prove_producer(ir, bindings, scopes, operands, def).map(|proof| (def.body, proof))
            })
            .collect();
        let mut result = Self::default();
        for proof in producers.values() {
            match proof.layout {
                ProducerLayout::Extension(_) => {
                    result.extensions.insert(proof.origin);
                }
                ProducerLayout::Materializer(_, kind) => {
                    result.materializers.insert(proof.origin, kind);
                }
            }
        }
        let bindings_with_values = monomorphic_bindings(source, definitions);
        let mut inline = Vec::new();
        let absent = TableValueKind::AbsentOptionals;
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            if !matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::TableRows | CoreOp::TableFrom), _)
            ) || result.materializers.contains_key(&origin)
                || scopes.witnessed_native_operand(origin, &node.ty)
            {
                continue;
            }
            if let Some(proof) = TableMaterializer::at(ir, origin) {
                if proof.has_optional_columns() && operands.prove_operand(proof.operand, absent) {
                    operands.admit(proof.operand, absent);
                    result.materializers.insert(origin, absent);
                    inline.push((origin, proof.operand));
                }
            }
        }
        let concrete_only: HashSet<_> = producers
            .values()
            .filter_map(|producer| match &producer.layout {
                ProducerLayout::Materializer(proof, TableValueKind::AbsentOptionals) => {
                    Some((producer.origin, proof.operand))
                }
                _ => None,
            })
            .chain(inline.iter().copied())
            .filter_map(|(origin, operand)| {
                (!operands.protects_symbolic_uses(operand, aliases)).then_some(origin)
            })
            .collect();
        let mut values = Vec::new();
        for (origin, _) in inline {
            if concrete_only.contains(&origin) {
                result.rejected.insert(origin);
            } else {
                values.push((origin, absent));
            }
        }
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
                        prove_call(source, scopes, origin, def, &proof.layout, args)
                    else {
                        result.rejected.insert(origin);
                        continue;
                    };
                    if symbolic && concrete_only.contains(&proof.origin) {
                        result.rejected.insert(origin);
                        continue;
                    }
                    let kind = match proof.layout {
                        ProducerLayout::Extension(_) => {
                            result.extension_returns.insert(origin, proof.origin);
                            TableValueKind::Empty
                        }
                        ProducerLayout::Materializer(_, kind) => {
                            result.materializer_returns.insert(origin, proof.origin);
                            kind
                        }
                    };
                    if symbolic {
                        values.push((origin, kind));
                    }
                }
                _ if node.ty.find_map(Type::variable_id).is_some() => {
                    result.rejected.insert(origin);
                }
                _ => {}
            }
        }
        while let Some((origin, kind)) = values.pop() {
            if result.values.insert(origin, kind).is_some() {
                continue;
            }
            if let Some(reads) = aliases.get(&origin) {
                values.extend(reads.iter().map(|&read| (read, kind)));
            }
            if !bindings_with_values.contains(&origin)
                && scopes.parents[origin.0].is_some_and(|parent| {
                    let parent = ExprId(parent);
                    let allowed = passive_observation(source, bindings, parent, origin, kind)
                        || kind == TableValueKind::Empty
                            && empty_query::admits_source_operand(ir, bindings, parent, origin);
                    !allowed
                })
            {
                result.rejected.insert(origin);
            }
        }
        result
    }

    pub(super) fn extension(&self, origin: ExprId) -> bool {
        self.extensions.contains(&origin)
    }

    pub(super) fn materializer(&self, origin: ExprId) -> Option<TableValueKind> {
        self.materializers.get(&origin).copied()
    }

    pub(super) fn value(&self, origin: ExprId) -> Option<TableValueKind> {
        self.values.get(&origin).copied()
    }

    pub(super) fn rejects(&self, origin: ExprId) -> bool {
        self.rejected.contains(&origin)
    }

    pub(super) fn extension_return(&self, origin: ExprId) -> Option<ExprId> {
        self.extension_returns.get(&origin).copied()
    }

    pub(super) fn materializer_return(&self, origin: ExprId) -> Option<ExprId> {
        self.materializer_returns.get(&origin).copied()
    }
}

pub(super) fn monomorphic_bindings(
    source: &HirProgram,
    definitions: &[&Definition],
) -> HashSet<ExprId> {
    definitions
        .iter()
        .filter_map(|def| {
            (def.formals.is_empty()
                && def.scheme.vars.is_empty()
                && def.scheme.row_lacks.is_empty()
                && def.scheme.constraints.is_empty()
                && def.scheme.ty == source.node(def.body).ty)
                .then_some(def.body)
        })
        .collect()
}

pub(super) fn passive_observation(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    parent: ExprId,
    operand: ExprId,
    kind: TableValueKind,
) -> bool {
    matches!(&source.node(parent).kind,
        ExprKind::Call(Target::Builtin(CoreOp::TableSchemaInfo | CoreOp::TableDescribeInfo | CoreOp::Count), args)
            if args.as_slice() == [operand])
        || empty_table_observer::admit_for_operand(source, bindings, parent, operand, kind)
            .is_some()
}

enum ProducerLayout<'a> {
    Extension(EmptyExtension<'a>),
    Materializer(TableMaterializer<'a>, TableValueKind),
}

struct TableProducer<'a> {
    definition: &'a Definition,
    origin: ExprId,
    layout: ProducerLayout<'a>,
    contextual: bool,
}

fn prove_producer<'a>(
    ir: ExecutionIr<'a>,
    bindings: &captura::CapturaBindings,
    scopes: &evidence_scope::EvidenceScopes,
    operands: &mut TableOperandProof<'_>,
    def: &'a Definition,
) -> Option<TableProducer<'a>> {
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
    let origin = table_origin(source, bindings, body)?;
    // A local alias may return this activation's authored table. A
    // separately published table cannot acquire this activation's layout.
    if !std::iter::successors(Some(origin), |id| scopes.parents[id.0].map(ExprId))
        .any(|ancestor| ancestor == body)
    {
        return None;
    }
    let result = remaining_type(&def.scheme.ty, arity)?;
    if let Some(proof) = TableMaterializer::at(ir, origin) {
        if contextual || !equivalent_type(result, proof.output) {
            return None;
        }
        let mut unwitnessed = false;
        let invalid = proof.output.find_map(|ty| {
            let Type::Var(id) = ty else {
                return None;
            };
            if scopes.formal_type(origin, *id) {
                return None;
            }
            unwitnessed = true;
            (!def.scheme.vars.contains(id)).then_some(())
        });
        if !unwitnessed || invalid.is_some() {
            return None;
        }
        let kind = if operands.prove_operand(proof.operand, TableValueKind::Empty) {
            TableValueKind::Empty
        } else if proof.has_optional_columns()
            && operands.prove_operand(proof.operand, TableValueKind::AbsentOptionals)
        {
            TableValueKind::AbsentOptionals
        } else {
            return None;
        };
        operands.admit(proof.operand, kind);
        return Some(TableProducer {
            definition: def,
            origin,
            layout: ProducerLayout::Materializer(proof, kind),
            contextual,
        });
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
    if !equivalent_type(result, proof.output)
        || !row.fields.iter().any(|(name, _)| {
            proof
                .vacant_variable(name)
                .is_some_and(|id| !scopes.formal_type(origin, id) && vacancy(id))
        })
        || !evidence.proves_types(&[proof.columns_type, proof.input], proof.output, vacancy)
        || !operands.prove_operand(proof.columns, TableValueKind::Empty)
    {
        return None;
    }
    operands.admit(proof.columns, TableValueKind::Empty);
    Some(TableProducer {
        definition: def,
        origin,
        layout: ProducerLayout::Extension(proof),
        contextual,
    })
}

fn table_origin(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    mut origin: ExprId,
) -> Option<ExprId> {
    for _ in 0..32 {
        let node = source.node(origin);
        let next = match &node.kind {
            ExprKind::Call(
                Target::Builtin(CoreOp::Extend | CoreOp::TableRows | CoreOp::TableFrom),
                _,
            ) => return Some(origin),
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
    proof: &ProducerLayout<'_>,
    args: &[ExprId],
) -> Option<bool> {
    let node = source.node(origin);
    if node.table_schema != source.instance_schema(&node.ty)
        || !checked_arguments(source, scopes, origin, &def.scheme.ty, args)
    {
        return None;
    }
    let witnessed = |ty: &Type| scopes.witnessed_native_operand(origin, ty);
    let proof = match proof {
        ProducerLayout::Extension(proof) => proof,
        ProducerLayout::Materializer(proof, _) => {
            // A witnessed cell type can itself contain a row that is
            // resolved before dispatch. The symbolic exception still
            // requires a layout with no unresolved row variables.
            let symbolic = !witnessed(&node.ty);
            return (!symbolic || proof.accepts_layout(source, &node.ty)).then_some(symbolic);
        }
    };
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

    const MATERIALIZERS: &str = r#"<< df
nil(unit:()):[(n,?~a,~a)] := []
columns(unit:()):.{id:[z],cell:[~a]} := .{cell := [], id := []}
literal(unit:()):#(n,?~a,~a) := #[]
rows(unit:()):#(n,?~a,~a) := #: (nil unit)
packed(unit:()):#.{cell:~a,id:z} := #: (columns unit)
held_literal := literal ()
alias := held_literal
held_rows := rows ()
held_packed := packed ()
total := # alias
"#;

    const ABSENT_MATERIALIZERS: &str = r#"<< df
columns(unit:()):.{id:[z],reason:[?~t]} := .{reason := [?0 ?0], id := [1z 2z]}
packed(unit:()):#.{id:z,reason:?~t} := #: (columns unit)
held := packed ()
alias := held
held_inline := #[.{id := 3z, reason := ?0}]
total := # alias
inline_total := # held_inline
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
        assert!(proof.local_value(alias) && !proof.rejects_table_layout_use(alias));
        assert!(proof.table_layout_count(ir, total).is_some());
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
            .table_layout_count(ExecutionIr::from_prepared(&forged), total)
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
        assert!(scopes(source).rejects_table_layout_use(reference));
        assert!(lower::complete_startup(prepared.execution_ir()).is_none());
    }

    #[test]
    fn materializers_require_exact_producers_and_keep_the_checked_layout_guard() {
        let syntax = crate::parser::parse(MATERIALIZERS).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let definitions: Vec<_> = source.groups.iter().flatten().collect();
        let literal = definitions[2].body;
        let rows = definitions[3].body;
        let packed = definitions[4].body;
        let alias = definitions[6].body;
        let total = definitions[9].body;
        let proof = scopes(source);
        assert!(proof.verified_empty_table(alias));
        assert!(proof.table_layout_count(ir, total).is_some());

        let lower = || lower::complete_startup(ir).expect("verified empty table producers");
        let mut image = lower();
        verify::module(ir, &image).unwrap();
        for producer in [literal, rows, packed] {
            assert_eq!(
                proof.table_materializer_kind(producer),
                Some(TableValueKind::Empty)
            );
            assert!(image.sites.iter().any(|site| {
                matches!(site.callee, Callee::Native(kernel)
                    if kernel.origin == producer && kernel.family == KernelFamily::EmptyTable)
            }));
        }
        let call = image
            .sites
            .iter_mut()
            .find(|site| site.table_materializer_return == Some(literal))
            .unwrap();
        call.table_materializer_return = Some(rows);
        assert!(verify::module(ir, &image).is_err());

        let mut image = lower();
        let (call, mut kernel) = image
            .sites
            .iter_mut()
            .find_map(|site| match site.callee {
                Callee::Native(kernel) if kernel.origin == packed => Some((site, kernel)),
                _ => None,
            })
            .unwrap();
        kernel.family = KernelFamily::Leaf;
        call.callee = Callee::Native(kernel);
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn materializers_need_an_authored_layout_and_empty_operands() {
        let syntax = crate::parser::parse(MATERIALIZERS).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let definitions: Vec<_> = source.groups.iter().flatten().collect();
        let literal = definitions[2].body;
        let mut forged = source.clone();
        forged.arena[literal.0].table_schema = None;
        assert!(scopes(&forged).table_materializer_kind(literal).is_none());

        let computed = MATERIALIZERS.replace(
            "nil(unit:()):[(n,?~a,~a)] := []",
            "nil(unit:()):[(n,?~a,~a)] := df.take 0n []",
        );
        let syntax = crate::parser::parse(&computed).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let rows = source.groups.iter().flatten().nth(3).unwrap().body;
        assert!(scopes(source).table_materializer_kind(rows).is_none());
        assert!(lower::complete_startup(prepared.execution_ir()).is_none());
    }

    #[test]
    fn materializer_preserves_a_cell_layout_witnessed_by_the_caller() {
        let syntax = crate::parser::parse(
            r#"<< df
empty(unit:()):#.{cell:~a} := #[]
build(witness:.{id:z, | ~r}):#.{cell:.{id:z, | ~r}} := empty ()
witness := .{id := 1z, tag := "has a witness"}
retained := build witness
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = lower::complete_startup(ir).expect("existing nested row witness");
        verify::module(ir, &image).unwrap();
    }

    #[test]
    fn absent_materializers_and_operand_returns_keep_their_exact_proof_kind() {
        let syntax = crate::parser::parse(ABSENT_MATERIALIZERS).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let definitions: Vec<_> = source.groups.iter().flatten().collect();
        let columns = definitions[0].body;
        let packed = definitions[1].body;
        let alias = definitions[3].body;
        let inline = definitions[4].body;
        let proof = scopes(source);
        assert_eq!(
            proof.verified_table_layout(alias),
            Some(TableValueKind::AbsentOptionals)
        );
        assert!(!proof.verified_empty_table(alias));
        assert_eq!(
            proof.table_materializer_kind(inline),
            Some(TableValueKind::AbsentOptionals)
        );

        let lower = || lower::complete_startup(ir).expect("verified absent-column materializers");
        let mut image = lower();
        verify::module(ir, &image).unwrap();
        let returned = image
            .sites
            .iter_mut()
            .find_map(|site| site.table_operand_return.as_mut())
            .unwrap();
        assert_eq!(
            (returned.origin, returned.kind),
            (columns, TableValueKind::AbsentOptionals)
        );
        returned.kind = TableValueKind::Empty;
        assert!(verify::module(ir, &image).is_err());

        let mut image = lower();
        let (call, mut kernel) = image
            .sites
            .iter_mut()
            .find_map(|site| match site.callee {
                Callee::Native(kernel) if kernel.origin == packed => Some((site, kernel)),
                _ => None,
            })
            .unwrap();
        assert_eq!(kernel.family, KernelFamily::AbsentTable);
        kernel.family = KernelFamily::EmptyTable;
        call.callee = Callee::Native(kernel);
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn sibling_operand_use_requires_a_concrete_result_type() {
        const SOURCE: &str = r#"<< df
rows(unit:()):[.{tag:s,cell:?~t}] := [.{tag := "row", cell := ?0}]
make(unit:()):#.{tag:s,cell:?~t} :=
    =>
        held := rows unit
        size := # held
        #: held
retained := make ()
"#;
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let retained = source.groups.iter().flatten().last().unwrap().body;
        assert!(scopes(source).rejects_table_layout_use(retained));
        assert!(lower::complete_startup(prepared.execution_ir()).is_none());

        let text = SOURCE.replace("retained :=", "retained:#.{tag:s,cell:?n} :=");
        let syntax = crate::parser::parse(&text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = lower::complete_startup(ir).expect("concretely typed sibling operand");
        verify::module(ir, &image).unwrap();
    }

    #[test]
    fn a_present_optional_with_an_unresolved_payload_has_no_layout_proof() {
        let syntax = crate::parser::parse(
            r#"<< df
make(unit:()):#.{id:z,reason:?[~t]} := #[.{id := 1z, reason := ?1 []}]
retained := make ()
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let producer = source.groups.iter().flatten().next().unwrap().body;
        assert!(scopes(source).table_materializer_kind(producer).is_none());
        assert!(lower::complete_startup(prepared.execution_ir()).is_none());
    }
}
