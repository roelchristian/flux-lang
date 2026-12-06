//! Follow exactly returned, unbound extension closures until the checked
//! application reaches their empty-column producer.
use super::*;

#[derive(Default)]
pub(super) struct DeferredExtensions {
    sites: HashMap<ExprId, DeferredExtensionSite>,
    closures: HashSet<ExprId>,
    vacant_captures: HashMap<ExprId, HashSet<u32>>,
    rejected: HashSet<ExprId>,
}

struct Stage<'a> {
    declared: &'a Type,
    result: DeferredExtensionResult,
    extension: &'a EmptyExtension<'a>,
}

impl DeferredExtensions {
    pub(super) fn derive(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
        producers: &HashMap<ExprId, TableProducer<'_>>,
        stored: &HashSet<ExprId>,
        aliases: &HashMap<ExprId, Vec<ExprId>>,
        operands: &TableOperandProof<'_>,
    ) -> (Self, Vec<ExprId>) {
        let mut proof = Self::default();
        let mut factories = HashMap::new();
        let mut stages = HashMap::new();
        for producer in producers.values() {
            let (Some(first), ProducerLayout::Extension(extension)) =
                (producer.closures.first(), &producer.layout)
            else {
                continue;
            };
            if producer.closures.iter().any(|closure| closure.arity != 1)
                || !operands.protects_symbolic_uses(extension.columns, TableValueKind::Empty)
            {
                continue;
            }
            factories.insert(producer.definition.body, (producer, *first));
            for (index, closure) in producer.closures.iter().enumerate() {
                let result = producer
                    .closures
                    .get(index + 1)
                    .map_or(DeferredExtensionResult::Table(producer.origin), |next| {
                        DeferredExtensionResult::Closure(next.body)
                    });
                stages.insert(
                    closure.body,
                    Stage {
                        declared: &source.node(closure.origin).ty,
                        result,
                        extension,
                    },
                );
            }
        }
        if factories.is_empty() {
            return (proof, Vec::new());
        }

        let mut pending = Vec::new();
        for (index, node) in source.arena.iter().enumerate() {
            let ExprKind::Call(Target::Symbol(symbol), args) = &node.kind else {
                continue;
            };
            let Some(body) = bindings.callable_body(*symbol) else {
                continue;
            };
            let Some((producer, first)) = factories.get(&body) else {
                continue;
            };
            let origin = ExprId(index);
            let def = producer.definition;
            if scopes.witnessed_native_operand(origin, &node.ty)
                || args.len() != def.formals.len()
                || node.table_schema != source.instance_schema(&node.ty)
                || !producer.checked_factory_arguments(source, scopes, origin, args)
                || !signature_instance_in(Some(source), &source.node(first.origin).ty, &node.ty)
            {
                continue;
            }
            proof.sites.insert(
                origin,
                DeferredExtensionSite {
                    callee_body: body,
                    result: DeferredExtensionResult::Closure(first.body),
                },
            );
            pending.push((origin, first.body));

            let extension = stages[&first.body].extension;
            let vacant: HashSet<_> = structural_table_row(extension.output)
                .into_iter()
                .flat_map(|row| &row.fields)
                .filter_map(|(name, _)| extension.vacant_variable(name))
                .filter(|&variable| {
                    def.scheme.vars.contains(&variable)
                        && !scopes.formal_type(producer.origin, variable)
                })
                .collect();
            for closure in &producer.closures {
                proof
                    .vacant_captures
                    .entry(closure.body)
                    .or_insert_with(|| vacant.clone());
            }
        }

        let mut tables = Vec::new();
        while let Some((origin, body)) = pending.pop() {
            if !proof.closures.insert(origin) {
                continue;
            }
            if let Some(reads) = aliases.get(&origin) {
                pending.extend(reads.iter().map(|&read| (read, body)));
            }
            if stored.contains(&origin) {
                continue;
            }
            let stage = &stages[&body];
            let application = scopes.parents[origin.0].map(ExprId).filter(|&application| {
                stage.checked_application(source, scopes, application, origin)
            });
            let Some(application) = application else {
                proof.rejected.insert(origin);
                continue;
            };
            proof.sites.insert(
                application,
                DeferredExtensionSite {
                    callee_body: body,
                    result: stage.result,
                },
            );
            if !scopes.witnessed_native_operand(application, &source.node(application).ty) {
                match stage.result {
                    DeferredExtensionResult::Closure(next) => pending.push((application, next)),
                    DeferredExtensionResult::Table(_) => tables.push(application),
                }
            }
        }
        (proof, tables)
    }

    pub(super) fn site(&self, origin: ExprId) -> Option<DeferredExtensionSite> {
        self.sites.get(&origin).copied()
    }

    pub(super) fn retains(&self, origin: ExprId) -> bool {
        self.closures.contains(&origin)
    }

    pub(super) fn rejects(&self, origin: ExprId) -> bool {
        self.rejected.contains(&origin)
    }

    pub(super) fn vacant_capture(&self, body: ExprId, variable: u32) -> bool {
        self.vacant_captures
            .get(&body)
            .is_some_and(|variables| variables.contains(&variable))
    }
}

impl Stage<'_> {
    fn checked_application(
        &self,
        source: &HirProgram,
        scopes: &evidence_scope::EvidenceScopes,
        application: ExprId,
        closure: ExprId,
    ) -> bool {
        let node = source.node(application);
        let ExprKind::Call(Target::Builtin(CoreOp::Apply), args) = &node.kind else {
            return false;
        };
        let &[callee, operand] = args.as_slice() else {
            return false;
        };
        let signature = &source.node(callee).ty;
        callee == closure
            && node.callee_type.is_none()
            && matches!(&node.evidence, Some(Operation::Builtin(name)) if name == "@")
            && node.table_schema == source.instance_schema(&node.ty)
            && signature_instance_in(Some(source), self.declared, signature)
            && checked_arguments(source, scopes, application, signature, &[operand])
            && match self.result {
                DeferredExtensionResult::Closure(_) => matches!(node.ty, Type::Fun(..)),
                DeferredExtensionResult::Table(_) => {
                    prove_extension_result(scopes, application, &node.ty, self.extension)
                }
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r#"<< df
empty:#.{note:s,id:z} := #[]
defer(rows:#.{id:z, | ~r}):n -> () -> #.{id:z,column:~t, | ~r} :=
    =>
        alias := rows
        \count -> \unit -> df.extend .{column := []} alias
saved := defer empty
stage := @ saved 7n
copy := stage
made := @ copy ()
total := # made
"#;

    #[test]
    fn deferred_extensions_recheck_the_exact_next_body_and_terminal_producer() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::complete_startup(ir).expect("verified closure stages");
        verify::module(ir, &image).unwrap();
        let sites: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(index, call)| Some((index, call.deferred_extension?)))
            .collect();
        let [(factory, outer), (stage, inner), (terminal, leaf)] = sites.as_slice() else {
            panic!("expected one factory and two checked applications");
        };
        assert_eq!(
            outer.result,
            DeferredExtensionResult::Closure(inner.callee_body)
        );
        assert_eq!(
            inner.result,
            DeferredExtensionResult::Closure(leaf.callee_body)
        );
        assert_eq!(
            leaf.result,
            DeferredExtensionResult::Table(leaf.callee_body)
        );
        for (index, original, forged) in [
            (*factory, *outer, None),
            (*stage, *inner, Some(*outer)),
            (
                *terminal,
                *leaf,
                Some(DeferredExtensionSite {
                    result: DeferredExtensionResult::Table(outer.callee_body),
                    ..*leaf
                }),
            ),
        ] {
            image.sites[index].deferred_extension = forged;
            assert!(verify::module(ir, &image).is_err());
            image.sites[index].deferred_extension = Some(original);
        }
    }

    #[test]
    fn deferred_symbolic_values_require_certified_uses() {
        let alternatives = [
            SOURCE.to_owned() + "values := .column made\n",
            SOURCE.to_owned() + "!^ =>\n    ! print copy\n",
            SOURCE.replace(
                "df.extend .{column := []}",
                "df.extend .{column := @ (\\flag -> []) 1b}",
            ),
        ];
        for text in alternatives {
            let syntax = crate::parser::parse(&text).unwrap();
            let prepared =
                crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            let ir = prepared.execution_ir();
            assert!(
                lower::complete_startup(ir).is_none()
                    || ExecutableModule::admit_strict_actions(ir)
                        .unwrap()
                        .is_none()
            );
        }
    }

    #[test]
    fn contextual_reification_keeps_its_ordinary_checked_signature() {
        let syntax = crate::parser::parse(
            r#"<< df
blank:#.{id:z} := #[]
defer(marker:n):() -> #.{id:z,column:~a} :=
    \unit -> df.extend .{column := []} blank
use(witness:~a):#.{id:z,column:~a} := @ (@ &defer 0n) ()
!^ =>
    ! print (df.schema (use 7n))
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let origin = source
            .arena
            .iter()
            .position(|node| matches!(node.kind, ExprKind::Reference(Target::Symbol(_))))
            .map(ExprId)
            .unwrap();
        let bindings = captura::CapturaBindings::new(source, true);
        let scopes = evidence_scope::EvidenceScopes::derive(source, &bindings).unwrap();
        assert!(scopes.witnessed_native_operand(origin, &source.node(origin).ty));
        assert!(!scopes.rejects_table_layout_use(origin));
        assert!(scopes.deferred_extension(origin).is_none());
    }
}
