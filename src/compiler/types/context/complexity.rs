//! Admission limits for the compiler's owned type trees.
//!
//! A small substitution graph can describe an exponentially large tree. Count
//! its expansion before `resolve` (or a scheme copy) allocates that tree. This
//! compiler limit is independent of runtime execution budgets.
use super::super::{Constraint, ConstructorHead, Row, Scheme, Type};
use super::{InferCtx, R};
use std::sync::atomic::{AtomicU8, Ordering};

const MAX_TYPE_NODES: usize = 16_384;
const MAX_TYPE_DEPTH: usize = 128;

fn step(nodes: &mut usize, depth: usize) -> Result<(), u8> {
    if depth > MAX_TYPE_DEPTH {
        return Err(2);
    }
    if *nodes == MAX_TYPE_NODES {
        return Err(1);
    }
    *nodes += 1;
    Ok(())
}

/// Check an already owned tree using the compiler's expansion budget,
/// without an inference context, substitutions, allocation or cloning.
/// The budget is charged before descending, including on raw HIR input.
pub(crate) fn admissible_owned_type(ty: &Type) -> bool {
    fn head(head: &ConstructorHead, depth: usize, nodes: &mut usize) -> Result<(), u8> {
        step(nodes, depth)?;
        for argument in head.fixed_arguments() {
            tree(argument, depth + 1, nodes)?;
        }
        Ok(())
    }
    fn tree(ty: &Type, depth: usize, nodes: &mut usize) -> Result<(), u8> {
        step(nodes, depth)?;
        match ty {
            Type::Seq(item) | Type::Optional(item) | Type::Action(item) | Type::Table(item) => {
                tree(item, depth + 1, nodes)?;
            }
            Type::ApplyCtor(_, item) => {
                // An abstract application has a distinct implicit head node.
                step(nodes, depth + 1)?;
                tree(item, depth + 1, nodes)?;
            }
            Type::Dict(a, b) | Type::Result(a, b) | Type::Fun(a, b) => {
                tree(a, depth + 1, nodes)?;
                tree(b, depth + 1, nodes)?;
            }
            Type::Tuple(items) | Type::Applied(_, items) => {
                for item in items {
                    tree(item, depth + 1, nodes)?;
                }
            }
            Type::Record(row) => {
                for (_, item) in &row.fields {
                    tree(item, depth + 1, nodes)?;
                }
            }
            Type::Constructor(constructor) => head(constructor, depth + 1, nodes)?,
            Type::Var(_) | Type::Prim(_) | Type::Nominal(_) | Type::Never => {}
        }
        Ok(())
    }
    tree(ty, 0, &mut 0).is_ok()
}

#[derive(Debug, Default)]
pub(super) struct TypeComplexity {
    failure: AtomicU8,
}

impl TypeComplexity {
    fn fail(&self, code: u8) -> String {
        let _ = self
            .failure
            .compare_exchange(0, code, Ordering::Relaxed, Ordering::Relaxed);
        self.error().expect("recorded type complexity failure")
    }

    fn error(&self) -> Option<String> {
        match self.failure.load(Ordering::Relaxed) {
            0 => None,
            1 => Some(format!("compiler type complexity limit exceeded: a type may expand to at most {MAX_TYPE_NODES} nodes")),
            2 => Some(format!("compiler type complexity limit exceeded: type expansion depth may be at most {MAX_TYPE_DEPTH}")),
            _ => unreachable!("type complexity failure code"),
        }
    }
}

struct Admission<'a> {
    cx: &'a InferCtx,
    nodes: usize,
    substitutions: bool,
    arguments: Option<&'a std::collections::BTreeMap<u32, &'a Type>>,
}

impl Admission<'_> {
    fn step(&mut self, depth: usize) -> R<()> {
        step(&mut self.nodes, depth).map_err(|code| self.cx.complexity.fail(code))
    }

    fn ty(&mut self, ty: &Type, depth: usize) -> R<()> {
        self.step(depth)?;
        match ty {
            Type::Var(id) if self.arguments.is_some() => {
                if let Some(actual) = self.arguments.and_then(|args| args.get(id)).copied() {
                    // Template substitution is simultaneous: an inserted
                    // lexical variable must not be substituted a second time.
                    let arguments = self.arguments.take();
                    let checked = self.ty(actual, depth + 1);
                    self.arguments = arguments;
                    checked?;
                }
            }
            Type::Var(id) if self.substitutions => {
                if let Some(ty) = self.cx.types.get(id) {
                    self.ty(ty, depth + 1)?;
                }
            }
            Type::Seq(t) | Type::Optional(t) | Type::Action(t) | Type::Table(t) => {
                self.ty(t, depth + 1)?;
            }
            Type::ApplyCtor(id, t) => {
                self.head(&ConstructorHead::Var(*id), depth + 1)?;
                self.ty(t, depth + 1)?;
            }
            Type::Dict(a, b) | Type::Result(a, b) | Type::Fun(a, b) => {
                self.ty(a, depth + 1)?;
                self.ty(b, depth + 1)?;
            }
            Type::Tuple(ts) | Type::Applied(_, ts) => {
                for ty in ts {
                    self.ty(ty, depth + 1)?;
                }
            }
            Type::Record(row) => self.row(row, depth)?,
            Type::Constructor(head) => self.head(head, depth + 1)?,
            Type::Var(_) | Type::Prim(_) | Type::Nominal(_) | Type::Never => {}
        }
        Ok(())
    }

    fn row(&mut self, row: &Row, depth: usize) -> R<()> {
        for (_, ty) in &row.fields {
            self.ty(ty, depth + 1)?;
        }
        if self.substitutions {
            if let Some(tail) = row.tail.and_then(|id| self.cx.rows.get(&id)) {
                self.step(depth + 1)?;
                self.row(tail, depth + 1)?;
            }
        }
        Ok(())
    }

    fn head(&mut self, head: &ConstructorHead, depth: usize) -> R<()> {
        self.step(depth)?;
        match head {
            ConstructorHead::Var(id) if self.arguments.is_some() => {
                if let Some(Type::Constructor(actual)) =
                    self.arguments.and_then(|args| args.get(id)).copied()
                {
                    let arguments = self.arguments.take();
                    let checked = self.head(actual, depth + 1);
                    self.arguments = arguments;
                    checked?;
                }
            }
            ConstructorHead::Var(id) if self.substitutions => {
                if let Some(head) = self.cx.constructors.get(id) {
                    self.head(head, depth + 1)?;
                }
            }
            _ => {
                for ty in head.fixed_arguments() {
                    self.ty(ty, depth + 1)?;
                }
            }
        }
        Ok(())
    }
}

impl InferCtx {
    /// A fatal admission failure stays attached to the compilation, including
    /// across speculative context clones and failed optional overload hints.
    pub fn complexity_error(&self) -> Option<String> {
        self.complexity.error()
    }

    fn admit(&self, ty: &Type, substitutions: bool) -> R<()> {
        if let Some(error) = self.complexity_error() {
            return Err(error);
        }
        Admission {
            cx: self,
            nodes: 0,
            substitutions,
            arguments: None,
        }
        .ty(ty, 0)
    }

    /// Check a tree before cloning or remapping it, without resolving variables.
    pub(crate) fn admit_type(&self, ty: &Type) -> R<()> {
        self.admit(ty, false)
    }

    /// Admit a child while assembling an owned tuple or record. Checking only
    /// the finished container would let many individually legal children
    /// allocate an arbitrarily large aggregate before its admission runs.
    /// `nodes` includes the container's root and previously admitted children.
    pub(crate) fn admit_type_member(&self, ty: &Type, nodes: &mut usize) -> R<()> {
        if let Some(error) = self.complexity_error() {
            return Err(error);
        }
        let mut admission = Admission {
            cx: self,
            nodes: *nodes,
            substitutions: false,
            arguments: None,
        };
        admission.ty(ty, 1)?;
        *nodes = admission.nodes;
        Ok(())
    }

    /// Check a curried function before building or copying its arrow chain.
    /// A flat source parameter list can otherwise create an unbounded owned
    /// type depth even when each individual parameter type is small.
    pub(crate) fn admit_function<'a>(
        &self,
        args: impl IntoIterator<Item = &'a Type>,
        out: &Type,
    ) -> R<()> {
        if let Some(error) = self.complexity_error() {
            return Err(error);
        }
        let mut admission = Admission {
            cx: self,
            nodes: 0,
            substitutions: false,
            arguments: None,
        };
        let mut depth = 0;
        for arg in args {
            admission.step(depth)?;
            admission.ty(arg, depth + 1)?;
            depth += 1;
        }
        admission.ty(out, depth)
    }

    /// Resolve only after a bounded, allocation-free walk of the expanded graph.
    pub fn try_resolve(&self, ty: &Type) -> R<Type> {
        self.admit(ty, true)?;
        Ok(self.resolve(ty))
    }

    /// Admit simultaneous nominal template substitution before it duplicates
    /// actual arguments into each occurrence of a parameter.
    pub(crate) fn admit_instantiation<'a>(
        &self,
        templates: impl IntoIterator<Item = &'a Type>,
        params: &[u32],
        args: &[Type],
    ) -> R<()> {
        if let Some(error) = self.complexity_error() {
            return Err(error);
        }
        let arguments = params.iter().copied().zip(args).collect();
        let mut admission = Admission {
            cx: self,
            nodes: 0,
            substitutions: false,
            arguments: Some(&arguments),
        };
        admission.step(0)?;
        for template in templates {
            admission.ty(template, 1)?;
        }
        Ok(())
    }

    pub fn try_free_vars(&self, ty: &Type) -> R<std::collections::BTreeSet<u32>> {
        let mut vars = std::collections::BTreeSet::new();
        super::schemes::free(&self.try_resolve(ty)?, &mut vars);
        Ok(vars)
    }

    pub fn try_generalize(
        &self,
        ty: &Type,
        env: &[Scheme],
        constraints: &[Constraint],
    ) -> R<Scheme> {
        self.admit(ty, true)?;
        for scheme in env {
            self.admit(&scheme.ty, true)?;
            for constraint in &scheme.constraints {
                self.admit(&constraint.ty, true)?;
            }
        }
        for constraint in constraints {
            self.admit(&constraint.ty, true)?;
        }
        Ok(self.generalize(ty, env, constraints))
    }

    pub fn try_instantiate(&mut self, scheme: &Scheme) -> R<(Type, Vec<Constraint>)> {
        self.admit_type(&scheme.ty)?;
        for constraint in &scheme.constraints {
            self.admit_type(&constraint.ty)?;
        }
        Ok(self.instantiate(scheme))
    }

    pub fn try_rigid_escapes(&self, ids: &[u32], outer: &[Scheme]) -> R<bool> {
        for scheme in outer {
            let leaked = |v: &u32| !scheme.vars.contains(v) && ids.contains(v);
            if self.try_free_vars(&scheme.ty)?.iter().any(leaked) {
                return Ok(true);
            }
            for constraint in &scheme.constraints {
                if self.try_free_vars(&constraint.ty)?.iter().any(leaked) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(super) fn try_resolve_row(&self, row: &Row) -> R<Row> {
        if let Some(error) = self.complexity_error() {
            return Err(error);
        }
        let mut admission = Admission {
            cx: self,
            nodes: 0,
            substitutions: true,
            arguments: None,
        };
        admission.step(0)?;
        admission.row(row, 0)?;
        Ok(self.resolve_row(row))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Prim;

    #[test]
    fn owned_type_admission_matches_the_compiler_budget_and_head_counting() {
        let unit = Type::Prim(Prim::Unit);
        let nested = |depth| (0..depth).fold(unit.clone(), |item, _| Type::Seq(Box::new(item)));
        let applied = Type::ApplyCtor(7, Box::new(unit.clone()));
        let cases = [
            unit.clone(),
            nested(MAX_TYPE_DEPTH),
            nested(MAX_TYPE_DEPTH + 1),
            Type::Tuple(vec![unit.clone(); MAX_TYPE_NODES - 1]),
            Type::Tuple(vec![unit.clone(); MAX_TYPE_NODES]),
            Type::Tuple(vec![applied.clone(); (MAX_TYPE_NODES - 1) / 3]),
            Type::Tuple(vec![applied; (MAX_TYPE_NODES - 1) / 3 + 1]),
            Type::Constructor(Box::new(ConstructorHead::Result(Box::new(nested(
                MAX_TYPE_DEPTH - 2,
            ))))),
            Type::Constructor(Box::new(ConstructorHead::Result(Box::new(nested(
                MAX_TYPE_DEPTH - 1,
            ))))),
        ];
        let expected = [true, true, false, true, false, true, false, true, false];
        for (ty, expected) in cases.into_iter().zip(expected) {
            assert_eq!(admissible_owned_type(&ty), expected);
            assert_eq!(InferCtx::new().admit_type(&ty).is_ok(), expected);
        }
    }
}
