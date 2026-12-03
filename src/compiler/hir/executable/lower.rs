use super::*;
use crate::{
    hir::{ExprKind, HirProgram, Target},
    resolve::SymbolId,
    types::Type,
};
use std::collections::HashMap;

struct Decl {
    origin: Origin,
    body: ExprId,
    formals: Vec<SymbolId>,
    inputs: Vec<Ty>,
    result: Ty,
}

struct Lower<'a> {
    source: &'a HirProgram,
    image: ExecutableModule,
    symbols: HashMap<SymbolId, FunctionId>,
    globals: HashMap<SymbolId, GlobalSlot>,
    decls: Vec<Decl>,
    literal_bytes: usize,
    callable_types: HashMap<&'a Type, Ty>,
}

pub(super) fn module(ir: ExecutionIr<'_>) -> Option<ExecutableModule> {
    let source = ir.program();
    if source.arena.len() > MAX_NODES
        || source.groups.len() > MAX_NODES
        || source
            .early_callables()
            .is_some_and(|early| !early.positions.is_empty())
    {
        return None;
    }
    let mut lower = Lower {
        source,
        image: ExecutableModule {
            code: Vec::new(),
            functions: Vec::new(),
            groups: Vec::new(),
            globals: Vec::new(),
            entry: None,
            constants: Vec::new(),
            sites: Vec::new(),
            types: SCALARS,
            callable_types: Vec::new(),
            sources: source
                .arena
                .iter()
                .map(|node| Source {
                    syntax: node.source_id,
                    span: node.span,
                })
                .collect(),
        },
        symbols: HashMap::new(),
        globals: HashMap::new(),
        decls: Vec::new(),
        literal_bytes: 0,
        callable_types: HashMap::new(),
    };
    lower.declare_all()?;
    for index in 0..lower.decls.len() {
        let decl = &lower.decls[index];
        let locals: HashMap<_, _> = decl
            .formals
            .iter()
            .enumerate()
            .map(|(i, symbol)| Some((*symbol, Reg(u16::try_from(i).ok()?))))
            .collect::<Option<_>>()?;
        let mut registers = decl.inputs.clone();
        let (origin, body, result, arity) = (
            decl.origin,
            decl.body,
            decl.result,
            u16::try_from(registers.len()).ok()?,
        );
        let start = lower.pc();
        let last = lower.expr(body, &locals, &mut registers, 0, None)?;
        if registers[usize::from(last.0)] != result {
            return None;
        }
        lower.emit(body, Instruction::Return(last))?;
        let end = lower.pc();
        lower.image.functions.push(Function {
            origin,
            start,
            end,
            arity,
            result,
            registers: registers.into_boxed_slice(),
        });
    }
    Some(lower.image)
}

impl<'a> Lower<'a> {
    fn ty(&mut self, ty: &'a Type) -> Option<Ty> {
        if let Some(ty) = scalar(ty) {
            return Some(ty);
        }
        if !callable_type(ty) {
            return None;
        }
        if let Some(id) = self.callable_types.get(ty) {
            return Some(*id);
        }
        if self.image.callable_types.len() == MAX_CALLABLE_TYPES {
            return None;
        }
        let id = Ty::Callable(u16::try_from(self.image.callable_types.len()).ok()?);
        self.image.callable_types.push(ty.clone());
        self.callable_types.insert(ty, id);
        Some(id)
    }

    fn declare_all(&mut self) -> Option<()> {
        for (group, defs) in self.source.groups.iter().enumerate() {
            let start = self.decls.len();
            for (slot, def) in defs.iter().enumerate() {
                if self.decls.len() >= MAX_NODES
                    || !def.scheme.vars.is_empty()
                    || !def.scheme.constraints.is_empty()
                    || !def.scheme.row_lacks.is_empty()
                    || self.source.shape_contracts(def.symbol).is_some()
                    || self
                        .source
                        .action_effect_contracts()
                        .contains_key(&def.symbol)
                {
                    return None;
                }
                let formals = if def.formals.is_empty() {
                    Vec::new()
                } else {
                    self.source.callable_descriptor(def.body)?.formals.to_vec()
                };
                let mut result = &def.scheme.ty;
                let mut inputs = Vec::with_capacity(formals.len());
                for _ in &formals {
                    let Type::Fun(input, remainder) = result else {
                        return None;
                    };
                    inputs.push(scalar(input)?);
                    result = remainder;
                }
                let id = FunctionId(self.decls.len() as u32);
                if formals.is_empty() {
                    let global = GlobalSlot(self.image.globals.len() as u32);
                    self.globals.insert(def.symbol, global);
                    self.image.globals.push(id);
                } else {
                    self.symbols.insert(def.symbol, id);
                }
                let result = if formals.is_empty() {
                    self.ty(result)?
                } else {
                    scalar(result)?
                };
                self.decls.push(Decl {
                    origin: Origin::Named {
                        group: group as u32,
                        slot: slot as u32,
                    },
                    body: def.body,
                    formals,
                    inputs,
                    result,
                });
            }
            self.image.groups.push(Group {
                first: FunctionId(start as u32),
                end: FunctionId(self.decls.len() as u32),
            });
        }
        if let Some(body) = self.source.entry {
            let node = self.source.node(body);
            if let Some(result) = scalar(&node.ty) {
                self.image.entry = Some(Entry::Scalar(FunctionId(self.decls.len() as u32)));
                self.decls.push(Decl {
                    origin: Origin::Entry,
                    body,
                    formals: Vec::new(),
                    inputs: Vec::new(),
                    result,
                });
            } else if reference_entry(node) && !self.decls.is_empty() {
                self.image.entry = Some(Entry::Reference(body));
            } else {
                return None;
            }
        }
        Some(())
    }

    fn signature(&self, id: FunctionId) -> Option<&'a Type> {
        let Origin::Named { group, slot } = self.decls.get(id.0 as usize)?.origin else {
            return None;
        };
        Some(&self.source.groups[group as usize][slot as usize].scheme.ty)
    }

    fn pc(&self) -> Pc {
        Pc(self.image.code.len() as u32)
    }

    fn emit(&mut self, source: ExprId, op: Instruction) -> Option<Pc> {
        if self.image.code.len() >= MAX_CODE {
            return None;
        }
        let at = self.pc();
        self.image.code.push(Located { source, op });
        Some(at)
    }

    fn expr(
        &mut self,
        id: ExprId,
        locals: &HashMap<SymbolId, Reg>,
        registers: &mut Vec<Ty>,
        depth: usize,
        assigned: Option<Reg>,
    ) -> Option<Reg> {
        if depth >= MAX_DEPTH {
            return None;
        }
        let node = self.source.node(id);
        let ty = self.ty(&node.ty)?;
        let dest = if let Some(reg) = assigned {
            if registers.get(usize::from(reg.0)) != Some(&ty) {
                return None;
            }
            reg
        } else {
            let reg = Reg(u16::try_from(registers.len()).ok()?);
            registers.push(ty);
            reg
        };
        self.emit(id, Instruction::Enter)?;
        match &node.kind {
            ExprKind::Literal(literal) => {
                // Keep the exact admitted token. Runtime policy still decides
                // whether and when numeric admission succeeds.
                self.literal_bytes += literal_bytes(ty, literal)?;
                if self.literal_bytes > MAX_LITERAL_BYTES {
                    return None;
                }
                let value = ConstId(self.image.constants.len() as u32);
                self.image.constants.push(Constant {
                    ty,
                    literal: literal.clone(),
                });
                self.emit(id, Instruction::Constant { dest, value })?;
            }
            ExprKind::Load(symbol) => {
                let binding = if let Some(reg) = locals.get(symbol) {
                    Binding::Formal(*reg)
                } else {
                    Binding::Global(*self.globals.get(symbol)?)
                };
                self.emit(id, Instruction::Read { dest, binding })?;
            }
            ExprKind::Reference(Target::Symbol(symbol)) => {
                let function = *self.symbols.get(symbol)?;
                if self.signature(function)? != &node.ty {
                    return None;
                }
                self.emit(id, Instruction::Reference { dest, function })?;
            }
            ExprKind::Call(target, args) => {
                if node.lift_mode.is_some_and(|mode| mode != LiftMode::Scalar) {
                    return None;
                }
                let callee = match target {
                    Target::Builtin(op)
                        if scalar_kernel(*op)
                            && scalar(&node.ty).is_some()
                            && args
                                .iter()
                                .all(|arg| scalar(&self.source.node(*arg).ty).is_some()) =>
                    {
                        Callee::Scalar(*op)
                    }
                    Target::Builtin(CoreOp::Apply) => {
                        let [callee, operand] = args.as_slice() else {
                            return None;
                        };
                        let signature = &self.source.node(*callee).ty;
                        let Type::Fun(input, output) = signature else {
                            return None;
                        };
                        if !callable_type(signature)
                            || **input != self.source.node(*operand).ty
                            || **output != node.ty
                        {
                            return None;
                        }
                        Callee::Indirect
                    }
                    Target::Symbol(symbol) => {
                        let target = *self.symbols.get(symbol)?;
                        let decl = &self.decls[target.0 as usize];
                        if args.len() > decl.formals.len() || args.is_empty() {
                            return None;
                        }
                        let signature = self.signature(target)?;
                        if node
                            .callee_type
                            .as_ref()
                            .is_some_and(|checked| checked != signature)
                        {
                            return None;
                        }
                        let mut result = signature;
                        for arg in args {
                            let Type::Fun(input, next) = result else {
                                return None;
                            };
                            if **input != self.source.node(*arg).ty {
                                return None;
                            }
                            result = next;
                        }
                        if *result != node.ty {
                            return None;
                        }
                        Callee::Direct(target)
                    }
                    _ => return None,
                };
                let operands = OperandWindow::new(registers.len(), args.len())?;
                for arg in args {
                    registers.push(self.ty(&self.source.node(*arg).ty)?);
                }
                let site = CallId(self.image.sites.len() as u32);
                self.image.sites.push(CallSite {
                    callee,
                    operands,
                    lift: node.lift_mode,
                    evidence: node.evidence.clone(),
                });
                if matches!(callee, Callee::Direct(_)) {
                    self.emit(id, Instruction::Resolve(site))?;
                }
                for (&arg, reg) in args.iter().zip(operands.iter()) {
                    self.expr(arg, locals, registers, depth + 1, Some(reg))?;
                }
                self.emit(id, Instruction::Call { dest, site })?;
            }
            ExprKind::Cases {
                branches,
                otherwise,
            } => {
                let mut joins = Vec::with_capacity(branches.len());
                for (predicate, arm) in branches {
                    let cond = self.expr(*predicate, locals, registers, depth + 1, None)?;
                    let branch = self.emit(id, Instruction::BranchFalse { cond, next: Pc(0) })?;
                    self.emit(id, Instruction::TailArm)?;
                    let source = self.expr(*arm, locals, registers, depth + 1, None)?;
                    self.emit(id, Instruction::Move { dest, source })?;
                    joins.push(self.emit(id, Instruction::Jump(Pc(0)))?);
                    let next = self.pc();
                    self.image.code[branch.0 as usize].op = Instruction::BranchFalse { cond, next };
                }
                self.emit(id, Instruction::TailArm)?;
                let source = self.expr(*otherwise, locals, registers, depth + 1, None)?;
                self.emit(id, Instruction::Move { dest, source })?;
                let join = self.pc();
                for jump in joins {
                    self.image.code[jump.0 as usize].op = Instruction::Jump(join);
                }
                return Some(dest);
            }
            _ => return None,
        }
        self.emit(id, Instruction::Finish(dest))?;
        Some(dest)
    }
}
