use super::*;

impl Verify<'_> {
    pub(super) fn verify_action_owner(
        &mut self,
        scope: ExprId,
        function: FunctionId,
        info: &Function,
    ) -> Result<(), Error> {
        let invalid = |message| diagnose(Span::default(), message);
        let action = PlainAction::admit(self.source, scope)
            .ok_or_else(|| invalid("action payload differs from its authored body or layout"))?;
        let result =
            scalar(action.payload).or_else(|| self.whole_types.get(action.payload).copied());
        if !self.image.general_actions()
            || info.arity != 0
            || !info.variables.is_empty()
            || result != Some(info.result)
            || self.actions.insert(scope, function).is_some()
        {
            return Err(invalid("invalid or repeated plain-action executable owner"));
        }
        Ok(())
    }

    pub(super) fn verify_action_coverage(&self) -> Result<(), Error> {
        let invalid = |message| diagnose(Span::default(), message);
        let (scope, root) = self.image.closed_root_action().expect("action mode");
        if self.source.entry != Some(scope)
            || self.actions.get(&scope) != Some(&root)
            || self
                .source
                .early_callables()
                .is_some_and(|plan| !plan.positions.is_empty())
            || self
                .image
                .functions
                .iter()
                .any(|function| !function.variables.is_empty())
        {
            return Err(invalid("invalid root action claim or evidence"));
        }
        for def in self.source.groups.iter().flatten() {
            if def.formals.is_empty()
                || !def.scheme.vars.is_empty()
                || !def.scheme.constraints.is_empty()
                || !self.callables.contains_key(&def.symbol)
            {
                return Err(invalid(
                    "plain-action image does not own its startup cohort",
                ));
            }
        }
        for (index, node) in self.source.arena.iter().enumerate() {
            if matches!(
                node.kind,
                ExprKind::Block {
                    suspended: true,
                    ..
                }
            ) && !self.actions.contains_key(&ExprId(index))
            {
                return Err(invalid(
                    "plain-action image is missing an authored suspension",
                ));
            }
            if let ExprKind::Closure { body, .. } = node.kind {
                if !self.bodies.contains_key(&body) {
                    return Err(invalid(
                        "plain-action image does not own its anonymous callable",
                    ));
                }
            }
            if let ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } = &node.kind {
                for item in steps {
                    if let Step::Define(def) = item {
                        if !def.formals.is_empty()
                            && (!def.scheme.vars.is_empty()
                                || !def.scheme.constraints.is_empty()
                                || !self.callables.contains_key(&def.symbol))
                        {
                            return Err(invalid(
                                "plain-action image does not own a local callable",
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn verify_action_body(
        &mut self,
        scope: ExprId,
        frame: &mut Frame<'_>,
    ) -> Result<Reg, Error> {
        let invalid = |message| diagnose(self.source.node(scope).span, message);
        let action = PlainAction::admit(self.source, scope)
            .ok_or_else(|| invalid("plain-action executable lacks exact source evidence"))?;
        self.expect(
            scope,
            frame,
            Instruction::Action(ActionInstruction::Body(action.layout)),
        )?;
        self.verify_steps(scope, action.steps, action.layout, frame, 0)?;
        if let Some(tail) = action.tail {
            self.expression(tail, frame, 0, None)
        } else {
            let dest = Reg(u16::try_from(frame.next_register)
                .map_err(|_| invalid("empty action result register overflow"))?);
            frame.next_register += 1;
            self.construct(scope, frame, Construct::EmptyBlock(dest))?;
            Ok(dest)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = include_str!("../../../../../benchmarks/transitus/actio-ii/mixed.flx");

    #[test]
    fn rejects_a_guarded_root_leaf_claimed_for_a_different_force() {
        let parsed =
            crate::parser::parse("!^ =>\n    ! print \"first\"\n    ! print \"second\"\n").unwrap();
        let checked = crate::semantic::prepare(&parsed, crate::semantic::Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let mut image = lower::actions(ir).expect("guarded root with two exact leaves");
        super::super::module(ir, &image).unwrap();
        let leaves = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(index, site)| {
                if let Callee::Context(context) = site.callee {
                    (context.op == CoreOp::IoPrint).then_some((index, context))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        let &[(first, original), (_, foreign)] = leaves.as_slice() else {
            panic!("expected two verified leaf calls");
        };
        image.sites[first].callee = Callee::Context(ContextSite {
            origin: foreign.origin,
            ..original
        });
        assert!(super::super::module(ir, &image).is_err());
    }

    #[test]
    fn rejects_forged_plain_action_owners_registers_and_payload_types() {
        let parsed = crate::parser::parse(SOURCE).unwrap();
        let checked = crate::semantic::prepare(&parsed, crate::semantic::Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let admit = || lower::actions(ir).expect("plain-action fixture lowers");
        let image = admit();
        super::super::module(ir, &image).unwrap();
        let (_, root) = image.closed_root_action().unwrap();
        let (suspend_at, dest, suspended) = image
            .code
            .iter()
            .enumerate()
            .find_map(|(at, node)| {
                if let Instruction::Action(ActionInstruction::Suspend { dest, function }) = node.op
                {
                    Some((at, dest, function))
                } else {
                    None
                }
            })
            .unwrap();
        assert_ne!(root, suspended);
        let mut forged = admit();
        forged.code[suspend_at].op = Instruction::Action(ActionInstruction::Suspend {
            dest,
            function: root,
        });
        let diagnostic = super::super::module(ir, &forged).unwrap_err();
        assert_eq!(
            diagnostic.start,
            image.span(image.code[suspend_at].source).start
        );

        let (force_at, dest) = image
            .code
            .iter()
            .enumerate()
            .find_map(|(at, node)| {
                if let Instruction::Action(ActionInstruction::Force { dest, .. }) = node.op {
                    Some((at, dest))
                } else {
                    None
                }
            })
            .unwrap();
        let mut forged = admit();
        forged.code[force_at].op =
            Instruction::Action(ActionInstruction::Force { dest, action: dest });
        let diagnostic = super::super::module(ir, &forged).unwrap_err();
        assert_eq!(
            diagnostic.start,
            image.span(image.code[force_at].source).start
        );

        let owner = image.action_block(suspended).unwrap();
        let mut bad_source = checked.hir().clone();
        bad_source.arena[owner.scope.0].ty = Type::Action(Box::new(Type::Prim(Prim::B)));
        let raw = ExecutionIr::admit(&bad_source).expect("existing structural raw admission");
        assert!(lower::actions(raw).is_none());
        let diagnostic = super::super::module(raw, &image).unwrap_err();
        assert!(
            diagnostic.message.contains("action payload differs"),
            "{diagnostic:?}"
        );
    }
}

#[cfg(test)]
#[test]
fn rejects_context_spelling_origin_and_same_signature_callback_substitution() {
    let source = include_str!("../../../../../benchmarks/transitus/actio-iii/mapped-bind.flx");
    let parsed = crate::parser::parse(source).unwrap();
    let prepared = crate::semantic::prepare(&parsed, crate::semantic::Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let image = lower::actions(ir).expect("checked contextual fixture");
    super::module(ir, &image).unwrap();
    let sites = image
        .sites
        .iter()
        .enumerate()
        .filter_map(|(index, call)| match call.callee {
            Callee::Context(site) if site.op == CoreOp::ActionMap => Some((index, site)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [(index, site), (_, other)] = sites.as_slice() else {
        panic!("expected two map sites")
    };
    assert_ne!(site.callback, other.callback);
    for malformed in [
        ContextSite {
            callback: other.callback,
            ..*site
        },
        ContextSite {
            origin: other.origin,
            ..*site
        },
        ContextSite {
            op: CoreOp::ActionBind,
            ..*site
        },
        ContextSite {
            callback: None,
            ..*site
        },
    ] {
        let mut forged = lower::actions(ir).unwrap();
        forged.sites[*index].callee = Callee::Context(malformed);
        assert!(super::module(ir, &forged).is_err());
    }
}
