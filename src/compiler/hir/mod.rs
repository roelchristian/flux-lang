//! Typed, owned execution IR retaining stable source syntax IDs.
mod callable;
mod callable_evidence;
mod effect_requirements;
pub(crate) mod executable;
mod kernel_call;
mod lexical_slots;
mod lower;
mod node;
mod program;
mod record_layout;
mod validate;

pub use crate::core::{
    lifting::LiftMode,
    operation::{ContextMethod, CoreOp},
};
pub use crate::diagnostic::Span;
pub(crate) use callable::{CallableDescriptor, CallableDescriptors};
pub(crate) use callable_evidence::{EvidenceId, EvidencePlan};
pub(crate) use effect_requirements::{EffectContract, EffectContractKind};
pub(crate) use executable::describe as describe_executable;
pub(crate) use kernel_call::{
    KernelCallDescriptor, KernelFamily, NativeKernelSite, SeededMode, SeededSite,
};
pub(crate) use lexical_slots::{DirectSlot, LayoutId, LexicalSlots};
pub(crate) use lower::lower_live;
pub use lower::{lower, Boundary, BoundaryKind};
pub use node::{
    BoundaryId, ConstructorDef, Definition, ExprId, ExprKind, ExprNode, Literal, MatchArm, Pattern,
    PipelineStage, RecoveryArm, Step, TableSchema, Target, ValuePattern, ValuePatternKind,
};
pub(crate) use program::CaptureSite;
pub use program::HirProgram;
pub use validate::validate;

/// Revision of the in-process execution admission and inspection contract.
pub const EXECUTION_IR_REVISION: u32 = 1;

/// A read-only view of HIR that has passed independent admission.
///
/// Admission does not grant host permissions or execute code. A changed
/// program must be admitted again; this borrow prevents mutation of its
/// public nodes while the witness is live.
///
/// ```compile_fail
/// use flux_lang::hir::{ExecutionIr, HirProgram};
/// fn change_while_borrowed(raw: &mut HirProgram) {
///     let checked = ExecutionIr::admit(raw).unwrap();
///     raw.entry = None;
///     let _ = checked.program();
/// }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct ExecutionIr<'a> {
    program: &'a HirProgram,
}

impl<'a> ExecutionIr<'a> {
    /// Independently validate a raw graph before exposing it for execution.
    pub fn admit(program: &'a HirProgram) -> Result<Self, crate::Error> {
        validate(program)?;
        Ok(Self { program })
    }

    pub fn revision(self) -> u32 {
        EXECUTION_IR_REVISION
    }

    /// Internal nodes remain compiler-owned and are not a serialized ABI.
    pub fn program(self) -> &'a HirProgram {
        self.program
    }

    pub(crate) fn from_prepared(program: &'a HirProgram) -> Self {
        Self { program }
    }
}

use crate::types::Type;

fn lift_for_call(
    op: CoreOp,
    args: &[ExprId],
    arena: &[ExprNode],
    result: &Type,
) -> Result<Option<LiftMode>, &'static str> {
    let Some(arity) = op.lift_arity() else {
        return Ok(None);
    };
    let mode = match (arity, args) {
        (1, [left]) => LiftMode::for_operands(&arena[left.0].ty, None)?,
        (2, [left, right]) => LiftMode::for_operands(&arena[left.0].ty, Some(&arena[right.0].ty))?,
        _ => return Err("invalid direct lifting arity"),
    };
    let dense = matches!(
        mode,
        LiftMode::LeftArray | LiftMode::RightArray | LiftMode::ArrayPair
    );
    if *result != Type::Never && dense != result.array_element().is_some() {
        return Err("HIR lifting evidence disagrees with result shape");
    }
    Ok(Some(mode))
}
