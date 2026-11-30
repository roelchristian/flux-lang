//! Conservative equivalence gate for source migrations; never evaluates code.
use super::{
    Definition, ExprKind, ExprNode, HirProgram, Span, Step, ValuePattern, ValuePatternKind,
};
use crate::core::operation::Operation;

impl HirProgram {
    /// Migrations may change source envelopes, but not typed execution.
    /// Comparing deterministic HIR identities rather than printing Debug
    /// also avoids randomized map iteration and any loss of literal bytes.
    pub(crate) fn same_migration_execution(&self, other: &Self) -> bool {
        self.entry == other.entry
            && self.constructors == other.constructors
            && self.constructor_parameters == other.constructor_parameters
            && self.ordered_effects == other.ordered_effects
            && self.nominal_schemas == other.nominal_schemas
            && self.contextual_methods == other.contextual_methods
            && self.nominal_constructor_positions == other.nominal_constructor_positions
            && self.nominal_payload_positions == other.nominal_payload_positions
            && self.standard_constructors == other.standard_constructors
            && self.shape_contracts == other.shape_contracts
            && self.effect_contracts == other.effect_contracts
            && self.groups.len() == other.groups.len()
            && self.groups.iter().zip(&other.groups).all(|(a, b)| {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| definition(a) == definition(b))
            })
            && self.arena.len() == other.arena.len()
            && self
                .arena
                .iter()
                .zip(&other.arena)
                .all(|(a, b)| same_expr(a, b))
    }
}

fn definition(def: &Definition) -> Definition {
    Definition {
        span: Span::default(),
        ..def.clone()
    }
}

fn strip_pattern(pattern: &mut ValuePattern) {
    pattern.span = Span::default();
    match &mut pattern.kind {
        ValuePatternKind::Constructor(_, fields) | ValuePatternKind::Tuple(fields) => {
            fields.iter_mut().for_each(strip_pattern);
        }
        ValuePatternKind::Sequence { prefix, rest } => {
            prefix.iter_mut().for_each(strip_pattern);
            if let Some(rest) = rest {
                strip_pattern(rest);
            }
        }
        ValuePatternKind::Record(fields) => {
            for (_, value) in fields {
                strip_pattern(value);
            }
        }
        ValuePatternKind::Optional(Some(value)) => strip_pattern(value),
        _ => {}
    }
}

fn expression_kind(kind: &ExprKind) -> ExprKind {
    let mut kind = kind.clone();
    match &mut kind {
        ExprKind::Fallible { steps, .. } | ExprKind::Block { steps, .. } => {
            for step in steps {
                if let Step::Define(definition) = step {
                    definition.span = Span::default();
                }
            }
        }
        ExprKind::Match { arms, .. } => {
            for arm in arms {
                arm.span = Span::default();
                strip_pattern(&mut arm.pattern);
            }
        }
        ExprKind::Recover { arms, .. } => {
            for arm in arms {
                arm.span = Span::default();
            }
        }
        _ => {}
    }
    kind
}

fn canonical(name: &str) -> &str {
    crate::builtins::lookup(name).map_or(name, |builtin| builtin.canonical)
}

fn evidence(a: &Option<Operation>, b: &Option<Operation>) -> bool {
    match (a, b) {
        (Some(Operation::Builtin(a)), Some(Operation::Builtin(b))) => canonical(a) == canonical(b),
        (
            Some(Operation::Numeric {
                operator: a,
                result: x,
            }),
            Some(Operation::Numeric {
                operator: b,
                result: y,
            }),
        ) => canonical(a) == canonical(b) && x == y,
        _ => a == b,
    }
}

fn same_expr(a: &ExprNode, b: &ExprNode) -> bool {
    a.ty == b.ty
        && a.table_schema == b.table_schema
        && a.lift_mode == b.lift_mode
        && a.callee_type == b.callee_type
        && evidence(&a.evidence, &b.evidence)
        && (a.kind == b.kind || expression_kind(&a.kind) == expression_kind(&b.kind))
}
