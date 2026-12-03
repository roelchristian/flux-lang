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
        let last = lower.expr(body, &locals, &mut registers, 0)?;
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

impl Lower<'_> {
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
                let (formals, signature) = if def.formals.is_empty() {
                    (Vec::new(), def.scheme.ty.clone())
                } else {
                    // Signatura's immutable metadata was independently
                    // derived during HIR admission.
                    let descriptor = self.source.callable_descriptor(def.body)?;
                    (descriptor.formals.to_vec(), descriptor.declared.clone())
                };
                let mut result = &signature;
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
                self.decls.push(Decl {
                    origin: Origin::Named {
                        group: group as u32,
                        slot: slot as u32,
                    },
                    body: def.body,
                    formals,
                    inputs,
                    result: scalar(result)?,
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
    ) -> Option<Reg> {
        if depth >= MAX_DEPTH {
            return None;
        }
        let node = self.source.node(id);
        let ty = scalar(&node.ty)?;
        let dest = Reg(u16::try_from(registers.len()).ok()?);
        registers.push(ty);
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
            ExprKind::Call(target, args) => {
                if node.lift_mode.is_some_and(|mode| mode != LiftMode::Scalar) {
                    return None;
                }
                let callee = match target {
                    Target::Builtin(op) if scalar_kernel(*op) => Callee::Scalar(*op),
                    Target::Symbol(symbol) => {
                        let target = *self.symbols.get(symbol)?;
                        let decl = &self.decls[target.0 as usize];
                        if args.len() != decl.formals.len() {
                            return None;
                        }
                        Callee::Direct(target)
                    }
                    _ => return None,
                };
                let site = CallId(self.image.sites.len() as u32);
                self.image.sites.push(CallSite {
                    callee,
                    operands: Box::new([]),
                    lift: node.lift_mode,
                    evidence: node.evidence.clone(),
                });
                if matches!(callee, Callee::Direct(_)) {
                    self.emit(id, Instruction::Resolve(site))?;
                }
                let operands: Box<[_]> = args
                    .iter()
                    .map(|arg| self.expr(*arg, locals, registers, depth + 1))
                    .collect::<Option<_>>()?;
                self.image.sites[site.0 as usize].operands = operands;
                self.emit(id, Instruction::Call { dest, site })?;
            }
            ExprKind::Cases {
                branches,
                otherwise,
            } => {
                let mut joins = Vec::with_capacity(branches.len());
                for (predicate, arm) in branches {
                    let cond = self.expr(*predicate, locals, registers, depth + 1)?;
                    let branch = self.emit(id, Instruction::BranchFalse { cond, next: Pc(0) })?;
                    self.emit(id, Instruction::TailArm)?;
                    let source = self.expr(*arm, locals, registers, depth + 1)?;
                    self.emit(id, Instruction::Move { dest, source })?;
                    joins.push(self.emit(id, Instruction::Jump(Pc(0)))?);
                    let next = self.pc();
                    self.image.code[branch.0 as usize].op = Instruction::BranchFalse { cond, next };
                }
                self.emit(id, Instruction::TailArm)?;
                let source = self.expr(*otherwise, locals, registers, depth + 1)?;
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
