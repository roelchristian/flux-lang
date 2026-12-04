//! Strict eager ownership of authored row literals, not arbitrary row sources.
//! Metadata proves construction only: cell admission and table allocation
//! still occur through the ordinary instructions at execution time.
use super::{
    ExecutionIr, ExprId, ExprKind, Install, LayoutId, NativeKernelSite, Origin, Startup, Type,
};
use crate::{
    builtins::{self, Availability, Effect},
    core::operation::Operation,
    hir::{kernel_call::native_closed_record_row, CoreOp, KernelFamily, TableSchema, Target},
};
use std::rc::Rc;

const MAX_TABLES: usize = 32;
const MAX_ROWS_PER_LITERAL: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Site {
    owner: Origin,
    root_slot: usize,
    body: ExprId,
    rows: ExprId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in super::super) struct LiteralRowsStartup(Rc<[Site]>);

impl LiteralRowsStartup {
    pub(in super::super) fn derive(ir: ExecutionIr<'_>) -> Option<Self> {
        let source = ir.program();
        let row_constructor = |id| {
            matches!(
                source.node(id).kind,
                ExprKind::Call(Target::Builtin(CoreOp::TableRows), _)
            )
        };
        if !source
            .groups
            .iter()
            .flatten()
            .any(|def| def.formals.is_empty() && row_constructor(def.body))
        {
            return None;
        }
        let schedule = Startup::lower(ir)?;
        schedule.verify(ir).ok()?;
        let slots = source.lexical_slots()?;
        let mut sites = Vec::new();
        for (root_slot, install) in schedule.bindings.iter().enumerate() {
            if install.install != Install::Initializer {
                continue;
            }
            let owner = Origin::Initializer {
                group: install.group,
                slot: install.position,
            };
            let def = owner.definition(source)?;
            let body = def.body;
            let node = source.node(body);
            if !row_constructor(body) {
                continue;
            }
            let publication = slots.binding(def.symbol)?;
            if publication.layout != LayoutId::ROOT
                || publication.index != root_slot
                || !def.scheme.vars.is_empty()
                || !def.scheme.constraints.is_empty()
                || !def.scheme.row_lacks.is_empty()
                || def.scheme.ty != node.ty
                || sites.len() >= MAX_TABLES
            {
                return None;
            }
            let rows = literal_rows(ir, body)?;
            sites.push(Site {
                owner,
                root_slot,
                body,
                rows,
            });
        }
        (!sites.is_empty()).then(|| Self(sites.into()))
    }

    pub(in super::super) fn kernel(
        &self,
        ir: ExecutionIr<'_>,
        owner: Origin,
        body: ExprId,
    ) -> Option<NativeKernelSite> {
        let site = self
            .0
            .iter()
            .find(|site| site.owner == owner && site.body == body)?;
        (literal_rows(ir, body)? == site.rows).then_some(NativeKernelSite {
            origin: body,
            operation: CoreOp::TableRows,
            family: KernelFamily::StartupData,
        })
    }
}

fn literal_rows(ir: ExecutionIr<'_>, body: ExprId) -> Option<ExprId> {
    let program = ir.program();
    let node = program.node(body);
    let call = ir.kernel_call(body)?;
    let &[rows] = call.operands() else {
        return None;
    };
    let ctor = builtins::for_operation(CoreOp::TableRows)?;
    let Type::Table(row) = call.result() else {
        return None;
    };
    let (Type::Record(row_shape), rows_expr) = (row.as_ref(), program.node(rows)) else {
        return None;
    };
    let ExprKind::Sequence(literals) = &rows_expr.kind else {
        return None;
    };
    // The exact ordinary sequence arm of TableRows takes only values and a
    // checked schema; it tracks row storage and constructs a table, never a
    // callback. Keep this proof local instead of changing the registry.
    if call.operation() != CoreOp::TableRows
        || ctor.availability != Availability::Runtime
        || ctor.effect != Effect::Pure
        || ctor.arity != 1
        || call.lift().is_some()
        || node.callee_type.is_some()
        || call.result() != &node.ty
        || !matches!(&node.evidence, Some(Operation::Builtin(name)) if name == ctor.canonical)
        || !native_closed_record_row(row)
        || !matches!(call.schema()?.as_ref(), TableSchema::Named(fields) if fields == &row_shape.fields)
        || !matches!(&rows_expr.ty, Type::Seq(input) if input == row)
        || literals.len() > MAX_ROWS_PER_LITERAL
    {
        return None;
    }
    for &literal in literals {
        let node = program.node(literal);
        let ExprKind::Record(fields) = &node.kind else {
            return None;
        };
        if &node.ty != row.as_ref()
            || fields.len() != row_shape.fields.len()
            || !fields.iter().zip(&row_shape.fields).all(
                |((actual_label, value), (expected_label, expected_ty))| {
                    let cell = program.node(*value);
                    actual_label.as_ref() == expected_label.as_str()
                        && &cell.ty == expected_ty
                        && matches!(cell.kind, ExprKind::Literal(_))
                },
            )
        {
            return None;
        }
    }
    Some(rows)
}

#[cfg(test)]
mod tests {
    use super::super::{
        super::{lower, verify, Callee, ExecutableModule},
        StartupClaim, VerifiedStartup,
    };
    use super::*;
    use crate::{parser, semantic};

    const FIXTURE: &str =
        include_str!("../../../../../benchmarks/initium_ii/eager-literal-rows.flx");

    #[test]
    fn literal_rows_startup_rejects_wrong_operation_owner_and_publication() {
        let parsed = parser::parse(FIXTURE).unwrap();
        let program = semantic::prepare(&parsed, semantic::Mode::Script).unwrap();
        let ir = program.execution_ir();
        let mut image = lower::islands_literal_rows(ir).unwrap();
        verify::module_with_literal_rows(ir, &image).unwrap();
        assert!(verify::module(ir, &image).is_err());
        let startup = VerifiedStartup::claim(ir, &image).unwrap().unwrap();
        let StartupClaim::LiteralRows(proof) = &image.startup_claim else {
            panic!("missing checked literal table proof");
        };
        let proof = proof.clone();
        assert_eq!(proof.0.len(), 3);

        let call = image
            .sites
            .iter()
            .position(|call| {
                matches!(call.callee, Callee::Native(site) if site.operation == CoreOp::TableRows)
            })
            .unwrap();
        let original = image.sites[call].callee;
        let Callee::Native(mut forged) = original else {
            unreachable!()
        };
        forged.operation = CoreOp::TableFrom;
        image.sites[call].callee = Callee::Native(forged);
        assert!(verify::module_with_literal_rows(ir, &image).is_err());
        image.sites[call].callee = original;

        let mut sites = proof.0.to_vec();
        sites[0].root_slot = sites[1].root_slot;
        image.startup_claim = StartupClaim::LiteralRows(LiteralRowsStartup(sites.into()));
        assert!(verify::module_with_literal_rows(ir, &image).is_err());
        assert!(startup.verify_attachment(ir, &image).is_err());

        let mut sites = proof.0.to_vec();
        sites[0].owner = sites[1].owner;
        image.startup_claim = StartupClaim::LiteralRows(LiteralRowsStartup(sites.into()));
        assert!(verify::module_with_literal_rows(ir, &image).is_err());
        image.startup_claim = StartupClaim::LiteralRows(proof);
        verify::module_with_literal_rows(ir, &image).unwrap();
        startup.verify_attachment(ir, &image).unwrap();

        let foreign_source = FIXTURE.replace("800z", "801z");
        let foreign_parsed = parser::parse(&foreign_source).unwrap();
        let foreign = semantic::prepare(&foreign_parsed, semantic::Mode::Script).unwrap();
        assert!(startup
            .verify_attachment(foreign.execution_ir(), &image)
            .is_err());
    }

    #[test]
    fn literal_rows_startup_declines_computed_cells_and_later_unowned_values() {
        for input in [
            FIXTURE.replace("800z", "(+ 799z 1z)"),
            FIXTURE.replace("!^ =>", "joined := *=[.id] ledger accounts\n!^ =>"),
        ] {
            let parsed = parser::parse(&input).unwrap();
            let program = semantic::prepare(&parsed, semantic::Mode::Script).unwrap();
            assert!(
                ExecutableModule::admit_literal_rows_islands(program.execution_ir())
                    .unwrap()
                    .is_none()
            );
        }
    }
}
