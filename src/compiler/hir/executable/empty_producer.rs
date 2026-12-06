//! Prove that extension columns contain no cells by following their actual
//! literal producers through immutable values and saturated named calls.
use super::native_prefix::remaining_type;
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct EmptyProducers {
    values: HashSet<ExprId>,
    returns: HashMap<ExprId, ExprId>,
}

impl EmptyProducers {
    pub(super) fn retains(&self, origin: ExprId) -> bool {
        self.values.contains(&origin)
    }

    pub(super) fn returned(&self, origin: ExprId) -> Option<ExprId> {
        self.returns.get(&origin).copied()
    }
}

struct EmptyValue {
    dependencies: Vec<ExprId>,
    producer: Option<ExprId>,
}

pub(super) struct EmptyProducerProof<'a> {
    source: &'a HirProgram,
    bindings: &'a captura::CapturaBindings,
    scopes: &'a evidence_scope::EvidenceScopes,
    definitions: HashMap<ExprId, &'a Definition>,
    checked: HashMap<ExprId, Option<EmptyValue>>,
    admitted: EmptyProducers,
}

impl<'a> EmptyProducerProof<'a> {
    pub(super) fn new(
        source: &'a HirProgram,
        bindings: &'a captura::CapturaBindings,
        scopes: &'a evidence_scope::EvidenceScopes,
        definitions: &[&'a Definition],
    ) -> Self {
        Self {
            source,
            bindings,
            scopes,
            definitions: definitions.iter().map(|&def| (def.body, def)).collect(),
            checked: HashMap::new(),
            admitted: EmptyProducers::default(),
        }
    }

    pub(super) fn prove_columns(&mut self, origin: ExprId) -> bool {
        matches!(self.source.node(origin).ty, Type::Record(_)) && self.prove(origin, 32)
    }

    /// Retain only the symbolic values that an admitted extension actually
    /// evaluates; a standalone call gains no new return authority.
    pub(super) fn admit_columns(&mut self, origin: ExprId) {
        let mut pending = vec![origin];
        while let Some(id) = pending.pop() {
            let Some(Some(value)) = self.checked.get(&id) else {
                continue;
            };
            if !self.admitted.values.insert(id) {
                continue;
            }
            if let Some(producer) = value.producer {
                self.admitted.returns.insert(id, producer);
            }
            pending.extend(&value.dependencies);
        }
    }

    pub(super) fn finish(self) -> EmptyProducers {
        self.admitted
    }

    fn prove(&mut self, origin: ExprId, fuel: u8) -> bool {
        let Some(fuel) = fuel.checked_sub(1) else {
            return false;
        };
        if let Some(proof) = self.checked.get(&origin) {
            return proof.is_some();
        }
        self.checked.insert(origin, None);
        let proof = self.derive(origin, fuel);
        let valid = proof.is_some();
        self.checked.insert(origin, proof);
        valid
    }

    fn derive(&mut self, origin: ExprId, fuel: u8) -> Option<EmptyValue> {
        let source = self.source;
        let node = source.node(origin);
        if node.lift_mode.is_some() || !empty_carrier(&node.ty) {
            return None;
        }
        let mut producer = None;
        let dependencies = match &node.kind {
            ExprKind::Sequence(items) if items.is_empty() && matches!(node.ty, Type::Seq(_)) => {
                Vec::new()
            }
            ExprKind::Record(fields) => {
                let Type::Record(row) = &node.ty else {
                    return None;
                };
                let labels: HashSet<_> = fields.iter().map(|(name, _)| name).collect();
                if labels.len() != fields.len() || fields.len() != row.fields.len() {
                    return None;
                }
                let mut children = Vec::new();
                for (field, id) in fields {
                    let (_, ty) = row.fields.iter().find(|(name, _)| name == field.as_ref())?;
                    if !equivalent_type(ty, &source.node(*id).ty) || !self.prove(*id, fuel) {
                        return None;
                    }
                    children.push(*id);
                }
                children
            }
            ExprKind::Load(symbol) => {
                let body = self.bindings.immutable_value(*symbol)?;
                if !signature_instance_in(Some(source), &source.node(body).ty, &node.ty)
                    || !self.prove(body, fuel)
                {
                    return None;
                }
                vec![body]
            }
            ExprKind::Block {
                suspended: false,
                tail: Some(tail),
                ..
            } => {
                if !equivalent_type(&source.node(*tail).ty, &node.ty) || !self.prove(*tail, fuel) {
                    return None;
                }
                vec![*tail]
            }
            ExprKind::Call(Target::Symbol(symbol), args) => {
                let body = self.bindings.callable_body(*symbol)?;
                let def = *self.definitions.get(&body)?;
                if def.formals.is_empty()
                    || def.formals.len() != args.len()
                    || !def.scheme.constraints.is_empty()
                    || !def.scheme.row_lacks.is_empty()
                    || source.shape_contracts(*symbol).is_some()
                    || !equivalent_type(
                        remaining_type(&def.scheme.ty, args.len())?,
                        &source.node(body).ty,
                    )
                    || !checked_arguments(source, self.scopes, origin, &def.scheme.ty, args)
                    || !self.prove(body, fuel)
                {
                    return None;
                }
                producer = Some(body);
                vec![body]
            }
            _ => return None,
        };
        Some(EmptyValue {
            dependencies,
            producer,
        })
    }
}

fn empty_carrier(ty: &Type) -> bool {
    match ty {
        Type::Seq(_) => true,
        Type::Record(row) => {
            row.tail.is_none()
                && !row.fields.is_empty()
                && row.fields.iter().all(|(_, ty)| matches!(ty, Type::Seq(_)))
        }
        _ => false,
    }
}

pub(super) fn checked_arguments(
    source: &HirProgram,
    scopes: &evidence_scope::EvidenceScopes,
    origin: ExprId,
    declared: &Type,
    args: &[ExprId],
) -> bool {
    let node = source.node(origin);
    let mut signature = node.callee_type.as_ref().unwrap_or(declared);
    if node.lift_mode.is_some() || !signature_instance_in(Some(source), declared, signature) {
        return false;
    }
    for argument in args {
        let Type::Fun(input, result) = signature else {
            return false;
        };
        let actual = &source.node(*argument).ty;
        if !equivalent_type(input, actual) || !scopes.witnessed_native_operand(origin, actual) {
            return false;
        }
        signature = result;
    }
    equivalent_type(signature, &node.ty)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r#"<< df
nil(unit:()):[~a] := []
other(unit:()):[~a] := []
columns(unit:()):.{x:[~a],y:[~b]} :=
    =>
        left := nil ()
        .{y := nil (), x := left}
grow(rows:#.{id:z, | ~r}):#.{id:z,x:~a,y:~b, | ~r} := df.extend (columns ()) rows
empty:#.{flag:b,id:z} := #[]
kept := grow empty
"#;

    fn scopes(source: &HirProgram) -> evidence_scope::EvidenceScopes {
        evidence_scope::EvidenceScopes::derive(source, &captura::CapturaBindings::new(source, true))
            .unwrap()
    }

    #[test]
    fn nil_and_record_returns_require_the_exact_consumed_producer() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let definitions: Vec<_> = source.groups.iter().flatten().collect();
        let nil = definitions[0].body;
        let other = definitions[1].body;
        let columns = definitions[2].body;
        let grow = definitions[3].body;
        let proof = scopes(source);
        assert!(proof.empty_extension_origin(grow));
        let mut image = lower::complete_startup(ir).expect("certified named empty producers");
        verify::module(ir, &image).unwrap();
        assert!(image
            .sites
            .iter()
            .any(|site| site.empty_producer_return == Some(columns)));
        let slot = image
            .sites
            .iter()
            .position(|site| site.empty_producer_return == Some(nil))
            .unwrap();
        for forged in [None, Some(other)] {
            image.sites[slot].empty_producer_return = forged;
            assert!(verify::module(ir, &image).is_err());
        }
    }

    #[test]
    fn a_known_empty_at_runtime_operation_is_not_a_literal_producer() {
        let text = SOURCE.replace(
            "nil(unit:()):[~a] := []",
            "nil(unit:()):[~a] := df.take 0n []",
        );
        let syntax = crate::parser::parse(&text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let grow = source.groups.iter().flatten().nth(3).unwrap().body;
        assert!(!scopes(source).empty_extension_origin(grow));
        assert!(lower::complete_startup(prepared.execution_ir()).is_none());
    }

    #[test]
    fn contextual_closure_result_can_close_the_empty_column_type() {
        let syntax = crate::parser::parse(
            r#"<< df
grow(rows:#.{id:z, | ~r}):() -> #.{id:z,x:~a, | ~r} :=
    \unit -> df.extend .{x := []} rows
empty:#.{flag:b,id:z} := #[]
kept:#.{flag:b,id:z,x:n} := @ (grow empty) ()
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let factory = source.groups.iter().flatten().next().unwrap().body;
        let ExprKind::Closure { body, .. } = source.node(factory).kind else {
            unreachable!();
        };
        assert!(scopes(source).empty_extension_origin(body));
        let image = lower::complete_startup(ir).expect("fully checked contextual closure result");
        verify::module(ir, &image).unwrap();
    }
}
