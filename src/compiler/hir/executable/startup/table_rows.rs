//! Strict eager ownership of authored row literals, not arbitrary row sources.
//! Metadata proves construction only: cell admission and table allocation
//! still occur through the ordinary instructions at execution time.
use super::{
    ExecutionIr, ExprId, ExprKind, Install, LayoutId, NativeKernelSite, Origin, Startup, Type,
};
use crate::{
    builtins::{self, Availability, Effect},
    core::operation::Operation,
    hir::{
        kernel_call::native_closed_record_row, CoreOp, DirectSlot, KernelFamily, TableSchema,
        Target,
    },
    resolve::SymbolId,
    types::Prim,
};
use std::rc::Rc;

const MAX_TABLES: usize = 32;
const MAX_JOINS: usize = 32;
const MAX_ROWS_PER_LITERAL: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Site {
    owner: Origin,
    root_slot: usize,
    body: ExprId,
    rows: ExprId,
    symbol: SymbolId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in super::super) struct LiteralRowsStartup {
    tables: Rc<[Site]>,
    joins: Rc<[Join]>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Join {
    owner: Origin,
    root_slot: usize,
    body: ExprId,
    keys: [ExprId; 2],
    tables: [Site; 2],
    result: Type,
}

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
        let mut tables = Vec::new();
        let mut joins = Vec::new();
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
            let literal = row_constructor(body);
            let join = matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::InnerJoin), _)
            );
            if !literal && !join {
                continue;
            }
            let publication = slots.binding(def.symbol)?;
            if publication.layout != LayoutId::ROOT
                || publication.index != root_slot
                || !def.scheme.vars.is_empty()
                || !def.scheme.constraints.is_empty()
                || !def.scheme.row_lacks.is_empty()
                || def.scheme.ty != node.ty
                || literal && tables.len() >= MAX_TABLES
                || join && joins.len() >= MAX_JOINS
            {
                return None;
            }
            if literal {
                let rows = literal_rows(ir, body)?;
                tables.push(Site {
                    owner,
                    root_slot,
                    body,
                    rows,
                    symbol: def.symbol,
                });
            } else if let Some(join) = keyed_join(ir, owner, root_slot, body, &tables) {
                joins.push(join);
            }
        }
        (!tables.is_empty()).then(|| Self {
            tables: tables.into(),
            joins: joins.into(),
        })
    }

    pub(in super::super) fn kernel(
        &self,
        ir: ExecutionIr<'_>,
        owner: Origin,
        body: ExprId,
    ) -> Option<NativeKernelSite> {
        if self
            .joins
            .iter()
            .any(|join| join.owner == owner && join.body == body)
        {
            return Some(NativeKernelSite {
                origin: body,
                operation: CoreOp::InnerJoin,
                family: KernelFamily::StartupData,
            });
        }
        let site = self
            .tables
            .iter()
            .find(|site| site.owner == owner && site.body == body)?;
        (literal_rows(ir, body)? == site.rows).then_some(NativeKernelSite {
            origin: body,
            operation: CoreOp::TableRows,
            family: KernelFamily::StartupData,
        })
    }

    pub(in super::super) fn key_reference(&self, owner: Origin, id: ExprId) -> bool {
        self.joins
            .iter()
            .any(|join| join.owner == owner && join.keys.contains(&id))
    }

    pub(in super::super) fn join_result(&self, owner: Origin, id: ExprId) -> bool {
        self.joins
            .iter()
            .any(|join| join.owner == owner && join.body == id)
    }

    pub(in super::super) fn contains_result(&self, ty: &Type) -> bool {
        self.joins.iter().any(|join| &join.result == ty)
    }
}

/// Both reads must denote already scheduled literal-table owners, not merely
/// a same-typed table or an alias. Pair schema and exact native key leaf are
/// re-derived from admitted HIR, never observed from actual row data.
fn keyed_join(
    ir: ExecutionIr<'_>,
    owner: Origin,
    root_slot: usize,
    body: ExprId,
    tables: &[Site],
) -> Option<Join> {
    let program = ir.program();
    let node = program.node(body);
    let call = ir.kernel_call(body)?;
    let spec = builtins::for_operation(CoreOp::InnerJoin)?;
    let &[left_key, right_key, left_read, right_read] = call.operands() else {
        return None;
    };
    if call.operation() != CoreOp::InnerJoin
        || spec.availability != Availability::Runtime
        || spec.effect != Effect::Pure
        || spec.arity != 4
        || call.lift().is_some()
        || node.callee_type.is_some()
        || call.result() != &node.ty
        || !matches!(&node.evidence, Some(Operation::Builtin(name)) if name == spec.canonical)
    {
        return None;
    }
    let slots = program.lexical_slots()?;
    let prior = |id| {
        let read = program.node(id);
        let ExprKind::Load(symbol) = read.kind else {
            return None;
        };
        let site = *tables
            .iter()
            .find(|site| site.symbol == symbol && site.root_slot < root_slot)?;
        let publication = slots.binding(symbol)?;
        (publication.layout == LayoutId::ROOT
            && publication.index == site.root_slot
            && slots.read(id) == Some(DirectSlot::Root(site.root_slot))
            && program.node(site.body).ty == read.ty)
            .then_some(site)
    };
    let left = prior(left_read)?;
    let right = prior(right_read)?;
    let Type::Table(left_row) = &program.node(left.body).ty else {
        return None;
    };
    let Type::Table(right_row) = &program.node(right.body).ty else {
        return None;
    };
    let Type::Table(output) = call.result() else {
        return None;
    };
    let Type::Tuple(fields) = output.as_ref() else {
        return None;
    };
    let [first, second] = fields.as_slice() else {
        return None;
    };
    if first != left_row.as_ref()
        || second != right_row.as_ref()
        || !matches!(call.schema()?.as_ref(), TableSchema::Positional(schema) if schema == fields)
    {
        return None;
    }
    let key = |id, row: &Type| {
        let n = program.node(id);
        let (ExprKind::Reference(Target::Projection(field)), Type::Fun(input, output)) =
            (&n.kind, &n.ty)
        else {
            return None;
        };
        let Type::Record(record) = row else {
            return None;
        };
        if input.as_ref() != row || **output != Type::Prim(Prim::Z) {
            return None;
        }
        let slot = record
            .fields
            .iter()
            .position(|(name, ty)| name.as_str() == field.as_ref() && *ty == Type::Prim(Prim::Z))?;
        (program.record_slot(id) == Some(slot)).then_some(field.as_ref())
    };
    if key(left_key, left_row)? != key(right_key, right_row)? {
        return None;
    }
    Some(Join {
        owner,
        root_slot,
        body,
        keys: [left_key, right_key],
        tables: [left, right],
        result: node.ty.clone(),
    })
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
        super::{lower, verify, Callee, Capture, ExecutableModule, Instruction, Reg},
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
        assert_eq!(proof.tables.len(), 3);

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

        let mut sites = proof.tables.to_vec();
        sites[0].root_slot = sites[1].root_slot;
        image.startup_claim = StartupClaim::LiteralRows(LiteralRowsStartup {
            tables: sites.into(),
            joins: proof.joins.clone(),
        });
        assert!(verify::module_with_literal_rows(ir, &image).is_err());
        assert!(startup.verify_attachment(ir, &image).is_err());

        let mut sites = proof.tables.to_vec();
        sites[0].owner = sites[1].owner;
        image.startup_claim = StartupClaim::LiteralRows(LiteralRowsStartup {
            tables: sites.into(),
            joins: proof.joins.clone(),
        });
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
            FIXTURE.replace(
                "!^ =>",
                "joined := *=[.id] ledger accounts\nordered := >:[.1.due] joined\n!^ =>",
            ),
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
    #[test]
    fn keyed_inner_join_rejects_forged_projection_or_table_suppliers() {
        const SOURCE: &str =
            include_str!("../../../../../benchmarks/initium_ii/eager-keyed-inner-join.flx");
        let parsed = parser::parse(SOURCE).unwrap();
        let prepared = semantic::prepare(&parsed, semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::islands_literal_rows(ir).unwrap();
        verify::module_with_literal_rows(ir, &image).unwrap();
        let startup = VerifiedStartup::claim(ir, &image).unwrap().unwrap();
        let StartupClaim::LiteralRows(proof) = &image.startup_claim else {
            panic!("missing literal rows proof");
        };
        let proof = proof.clone();
        assert_eq!(proof.joins.len(), 1);
        let (pc, dest) = image
            .code
            .iter()
            .enumerate()
            .find_map(|(pc, node)| {
                if let Instruction::Capture(Capture::JoinKey { dest }) = &node.op {
                    (node.source == proof.joins[0].keys[0]).then_some((pc, *dest))
                } else {
                    None
                }
            })
            .unwrap();
        image.code[pc].op = Instruction::Capture(Capture::JoinKey {
            dest: Reg(dest.0 + 1),
        });
        assert!(verify::module_with_literal_rows(ir, &image).is_err());
        image.code[pc].op = Instruction::Capture(Capture::JoinKey { dest });

        let mut joins = proof.joins.to_vec();
        joins[0].tables.swap(0, 1);
        image.startup_claim = StartupClaim::LiteralRows(LiteralRowsStartup {
            tables: proof.tables.clone(),
            joins: joins.into(),
        });
        assert!(verify::module_with_literal_rows(ir, &image).is_err());
        assert!(startup.verify_attachment(ir, &image).is_err());
        image.startup_claim = StartupClaim::LiteralRows(proof);
        verify::module_with_literal_rows(ir, &image).unwrap();

        for source in [
            SOURCE.replace(
                "paired := *=[.id] left right",
                "alias := right\npaired := *=[.id] left alias",
            ),
            SOURCE.replace("*=[.id] left right", "*= .id .tag left right"),
        ] {
            let parsed = parser::parse(&source).unwrap();
            let program = semantic::prepare(&parsed, semantic::Mode::Script).unwrap();
            assert!(
                ExecutableModule::admit_literal_rows_islands(program.execution_ir())
                    .unwrap()
                    .is_none()
            );
        }
    }
}
