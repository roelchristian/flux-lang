//! Private, typed register image derived from independently admitted HIR.
//! Registrum optionally executes the verified scalar image.
mod lower;
mod verify;

#[cfg(test)]
mod tests;

use super::{CoreOp, ExecutionIr, ExprId, LiftMode, Literal, Span};
use crate::{core::operation::Operation, parser::SyntaxId, types::Prim, Error};

const MAX_NODES: usize = 65_536;
const MAX_CODE: usize = MAX_NODES * 8;
const MAX_DEPTH: usize = 96;
const MAX_LITERAL_BYTES: usize = 4 * 1024 * 1024;
const SCALARS: [Prim; 9] = [
    Prim::N,
    Prim::Z,
    Prim::Q,
    Prim::D,
    Prim::R,
    Prim::B,
    Prim::C,
    Prim::Unit,
    Prim::Cx,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Ty(u8);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Reg(pub(crate) u16);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Pc(pub(crate) u32);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FunctionId(pub(crate) u32);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct GlobalSlot(pub(crate) u32);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ConstId(pub(crate) u32);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CallId(pub(crate) u32);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Origin {
    Named { group: u32, slot: u32 },
    Entry,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Entry {
    Scalar(FunctionId),
    /// An authored suspended entry is left to the reference interpreter.
    Reference(ExprId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Callee {
    Scalar(CoreOp),
    Direct(FunctionId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Binding {
    Formal(Reg),
    Global(GlobalSlot),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Instruction {
    /// Begin an authored expression; the future machine charges it here.
    Enter,
    Constant {
        dest: Reg,
        value: ConstId,
    },
    Read {
        dest: Reg,
        binding: Binding,
    },
    /// Read/check the callable shell before any authored operand.
    Resolve(CallId),
    Call {
        dest: Reg,
        site: CallId,
    },
    BranchFalse {
        cond: Reg,
        next: Pc,
    },
    /// The selected arm is a tail transition, not an extra evaluation frame.
    TailArm,
    /// Alias the already checked arm value; no additional authored work.
    Move {
        dest: Reg,
        source: Reg,
    },
    Jump(Pc),
    Finish(Reg),
    Return(Reg),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Located {
    pub(crate) source: ExprId,
    pub(crate) op: Instruction,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Source {
    syntax: SyntaxId,
    span: Span,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Constant {
    ty: Ty,
    literal: Literal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CallSite {
    pub(crate) callee: Callee,
    pub(crate) operands: Box<[Reg]>,
    pub(crate) lift: Option<LiftMode>,
    pub(crate) evidence: Option<Operation>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Function {
    pub(crate) origin: Origin,
    pub(crate) start: Pc,
    end: Pc,
    pub(crate) arity: u16,
    result: Ty,
    registers: Box<[Ty]>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Group {
    first: FunctionId,
    end: FunctionId,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ExecutableModule {
    pub(crate) code: Vec<Located>,
    pub(crate) functions: Vec<Function>,
    /// Install callable shells before each group's eager initializers.
    groups: Vec<Group>,
    pub(crate) globals: Vec<FunctionId>,
    entry: Option<Entry>,
    constants: Vec<Constant>,
    pub(crate) sites: Vec<CallSite>,
    types: [Prim; SCALARS.len()],
    sources: Vec<Source>,
}

impl Function {
    pub(crate) fn register_count(&self) -> usize {
        self.registers.len()
    }
}

fn scalar(ty: &crate::types::Type) -> Option<Ty> {
    let crate::types::Type::Prim(p) = ty else {
        return None;
    };
    SCALARS.iter().position(|x| x == p).map(|i| Ty(i as u8))
}

/// Require the literal representation to agree with the checked scalar
/// slot, without parsing a numeric atom or charging its execution policy.
fn literal_bytes(ty: Ty, literal: &Literal) -> Option<usize> {
    match (SCALARS.get(usize::from(ty.0))?, literal) {
        (Prim::N | Prim::Z | Prim::Q | Prim::D | Prim::R, Literal::Integer(_)) => Some(0),
        (Prim::R, Literal::Numeric(text)) => Some(text.len()),
        (Prim::N | Prim::Z | Prim::Q | Prim::D, Literal::Numeric(text)) if !text.ends_with('r') => {
            Some(text.len())
        }
        (Prim::B, Literal::Bool(_)) | (Prim::C, Literal::Char(_)) | (Prim::Unit, Literal::Unit) => {
            Some(0)
        }
        _ => None,
    }
}

fn reference_entry(node: &super::ExprNode) -> bool {
    matches!(node.ty, crate::types::Type::Action(_))
        && matches!(
            node.kind,
            super::ExprKind::Block {
                suspended: true,
                ..
            }
        )
}

/// These kernels do not force actions, read the host or invoke callbacks.
/// The catalogue's purity bit alone would not establish the last property.
fn scalar_kernel(op: CoreOp) -> bool {
    use CoreOp::*;
    matches!(
        op,
        Add | Sub
            | Mul
            | Div
            | Quotient
            | Remainder
            | Pow
            | Negate
            | Abs
            | Sqrt
            | Lt
            | Le
            | Gt
            | Ge
            | Equal
            | NotEqual
            | EqualWhole
            | Not
            | And
            | Or
    )
}

fn diagnose(span: Span, message: &str) -> Error {
    crate::diagnostic::Diagnostic::new(
        crate::diagnostic::Category::InvalidHir,
        span,
        format!("invalid executable IR: {message}"),
    )
    .into_error()
}

impl ExecutableModule {
    pub(crate) fn span(&self, id: ExprId) -> Span {
        self.sources[id.0].span
    }

    pub(crate) fn register_primitive(&self, function: FunctionId, register: Reg) -> Prim {
        let id = self.functions[function.0 as usize].registers[usize::from(register.0)];
        self.types[usize::from(id.0)]
    }

    pub(crate) fn constant(&self, id: ConstId) -> (&Literal, Prim) {
        let constant = &self.constants[id.0 as usize];
        (&constant.literal, self.types[usize::from(constant.ty.0)])
    }

    /// Compile below the HIR admission boundary. A clean decline is different
    /// from a malformed compiler image.
    pub(crate) fn admit(ir: ExecutionIr<'_>) -> Result<Option<Self>, Error> {
        let image = lower::module(ir);
        if let Some(image) = &image {
            verify::module(ir, image)?;
        }
        Ok(image)
    }
}

pub(crate) fn describe(ir: ExecutionIr<'_>) -> Result<String, Error> {
    let Some(image) = ExecutableModule::admit(ir)? else {
        return Ok("executable_ir\tdeclined\n".to_owned());
    };
    let entry = match image.entry {
        Some(Entry::Scalar(_)) => "scalar",
        Some(Entry::Reference(_)) => "reference",
        None => "none",
    };
    Ok(format!(
        "executable_ir\tvalidated\nfunctions\t{}\ninstructions\t{}\nconstants\t{}\ncall_sites\t{}\nentry\t{entry}\n",
        image.functions.len(),
        image.code.len(),
        image.constants.len(),
        image.sites.len()
    ))
}
