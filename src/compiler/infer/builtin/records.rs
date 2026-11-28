//! Structural transformations and checked, same-type record accessors. Only the
//! path/drop constructors require selector syntax; all other uses consume types.
use super::super::{f, o, Engine, Env, R};
use crate::{
    parser::Expr,
    types::{Row, Type},
};

impl Engine<'_> {
    fn structural_operand(&mut self, ty: &Type) -> R<Row> {
        let ty = self.cx.resolve(ty);
        match ty {
            Type::Record(row) => Ok(row),
            Type::Var(_) => {
                let row = Row {
                    fields: vec![],
                    tail: Some(self.cx.fresh_row()),
                };
                self.unify(&ty, &Type::Record(row.clone()))?;
                Ok(row)
            }
            _ => Err(self.err("row merge/drop requires a structural record, not a nominal value")),
        }
    }

    fn merge_records(&mut self, left: &Type, right: &Type) -> R<Type> {
        let mut left = self.structural_operand(left)?;
        let right = self.structural_operand(right)?;
        if left.tail.is_some() && right.tail.is_some() {
            return Err(self.err("rec.merge cannot prove disjointness of two open row tails"));
        }
        // The current row calculus represents a tail only *after* all known
        // fields. An unknown left tail followed by new fields would give a
        // misleading column order in typed (including empty) table layouts.
        if left.tail.is_some() && !right.fields.is_empty() {
            return Err(self.err("rec.merge cannot append fields after an open left row tail; supply a closed left type"));
        }
        left.tail = left.tail.or(right.tail);
        left.fields.extend(right.fields);
        let result = Type::Record(left);
        // Checks duplicates now and records the forbidden labels for any future
        // instantiation of the remaining open tail, even after generalisation.
        self.cx.register(&result).map_err(|msg| self.err(msg))?;
        Ok(result)
    }

    fn record_selector<'a>(&self, expr: &'a Expr) -> R<&'a str> {
        if let Expr::Ref(name) = expr {
            if let Some(label) = name.strip_prefix('.') {
                if label.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                    && crate::builtins::runtime_arity(name) == Some(1)
                {
                    return Ok(label);
                }
            }
        }
        Err(self.err("expected an authored named field selector such as &.x"))
    }

    // The ordinary function signatures of operations without syntax arguments.
    // Used for first-class references and to propagate context into direct calls.
    fn record_params(&mut self, name: &str) -> (Vec<Type>, Type) {
        let root = self.cx.fresh();
        let focus = self.cx.fresh();
        let lens = Type::lens(root.clone(), focus.clone());
        match name {
            "rec.then" => {
                let inner = self.cx.fresh();
                (
                    vec![lens, Type::lens(focus, inner.clone())],
                    Type::lens(root, inner),
                )
            }
            "rec.get" => (vec![lens, root], focus),
            "rec.set" => (vec![lens, focus, root.clone()], root),
            "rec.over" => (vec![lens, f(focus.clone(), focus), root.clone()], root),
            "rec.preview" => (vec![lens, o(root)], o(focus)),
            "rec.over_some" => (
                vec![lens, f(focus.clone(), focus), o(root.clone())],
                o(root),
            ),
            _ => unreachable!("record operation identity"),
        }
    }

    pub(super) fn record_types(&mut self, name: &str, args: &[Type]) -> R<Type> {
        if name == "rec.merge" {
            return self.merge_records(&args[0], &args[1]);
        }
        if matches!(name, "rec.path" | "rec.drop") {
            return Err(self.err(format!("{name} requires a static field selector")));
        }
        let (params, out) = self.record_params(name);
        for (arg, param) in args.iter().zip(&params) {
            self.unify(arg, param)?;
        }
        Ok(out)
    }

    pub(super) fn record_call(
        &mut self,
        env: &Env,
        name: &str,
        args: &[Expr],
        want: Option<&Type>,
        effect: bool,
    ) -> R<Type> {
        match name {
            "rec.path" | "rec.drop" => {
                let label = self.record_selector(&args[0])?;
                let root = if name == "rec.drop" {
                    self.expr(env, &args[1], None, effect)?
                } else {
                    self.cx.fresh()
                };
                if root == Type::Never {
                    // Operand divergence removes the record shape, not the
                    // requirement that the authored selector itself is checked.
                    self.expr(env, &args[0], None, effect)?;
                    return Ok(Type::Never);
                }
                let focus = self.cx.fresh();
                let output = Type::lens(root.clone(), focus.clone());
                if name == "rec.path" {
                    if let Some(want) = want {
                        self.unify(&output, want)?;
                    }
                }
                self.expr(env, &args[0], Some(&f(root.clone(), focus)), effect)?;
                if name == "rec.drop" {
                    let mut row = self.structural_operand(&root)?;
                    row.fields.retain(|(key, _)| key != label);
                    Ok(Type::Record(row))
                } else {
                    // Reject selectors lifted across collections/tuples. Only
                    // structural and nominal records implement total updates.
                    self.row(&root)?;
                    Ok(output)
                }
            }
            "rec.merge" => {
                let a = self.expr(env, &args[0], None, effect)?;
                let b = self.expr(env, &args[1], None, effect)?;
                if a == Type::Never || b == Type::Never {
                    Ok(Type::Never)
                } else {
                    self.merge_records(&a, &b)
                }
            }
            _ => {
                let (params, out) = self.record_params(name);
                if let Some(want) = want {
                    self.unify(&out, want)?;
                }
                // A concrete record may select a nominal path rather than an
                // open structural one. This is type-check order, not evaluation.
                let order: &[usize] = match name {
                    "rec.then" => &[0, 1],
                    "rec.get" | "rec.preview" => &[1, 0],
                    _ => &[2, 0, 1],
                };
                let mut returns = true;
                for &i in order {
                    returns &= self.expr(env, &args[i], Some(&params[i]), effect)? != Type::Never;
                }
                Ok(if returns { out } else { Type::Never })
            }
        }
    }
}
