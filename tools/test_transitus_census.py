"""Independent negative tests: additions must not inherit a default owner."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

import transitus_census as census


class CensusTests(unittest.TestCase):
    def test_installed_cli_and_representative_routes(self):
        out = subprocess.check_output([sys.executable, "-B", str(census.ROOT / "tools/transitus_census.py"),
                                       "--json"], cwd=tempfile.gettempdir())
        items = json.loads(out)
        keys = [(r["family"], r["name"]) for r in items]
        self.assertEqual(keys, sorted(set(keys)))
        rows = dict(zip(keys, items))
        for family, name, owner in (
            ("hir.ExprKind", "Recover", "mixed"), ("hir.ExprKind", "Dictionary", "mixed"), ("image.Construct", "Push", "vm-owned"),
            ("operation.CoreOp", "Fold", "mixed"), ("operation.CoreOp", "Add", "native-owned"),
            ("image.Entry", "Scalar", "mixed"), ("image.Binding", "Formal", "mixed"), ("image.Instruction", "Constant", "mixed"),
            ("operation.CoreOp", "ArrayForm", "mixed"),
            ("operation.CoreOp", "ArrayDot", "native-owned"), ("image.Instruction", "Jump", "vm-owned"),
            ("operation.CoreOp", "ArrayAxes", "native-owned"), ("operation.CoreOp", "ArrayRavel", "native-owned"),
            ("kernel.KernelFamily", "Spectrum", "native-owned"), ("operation.CoreOp", "LinEigh", "native-owned"),
            ("operation.CoreOp", "LinEigshApply", "mixed"), ("image.Callee", "Spectral", "mixed"),
            ("kernel.KernelFamily", "ClosedOptional", "native-owned"), ("value.V", "Optional", "mixed"),
            ("kernel.KernelFamily", "OrdinaryDenseUnary", "mixed"),
            ("operation.CoreOp", "Present", "native-owned"), ("operation.CoreOp", "Unwrap", "native-owned"),
            ("operation.CoreOp", "Has", "native-owned"), ("operation.CoreOp", "ActionPure", "mixed"),
            ("value.Action", "IoRead", "mixed"), ("api.host", "run_admitted_in_host", "mixed"),
            ("repl.Expression", "Schema", "unsupported"), ("boundary.runtime", "force-entry", "unsupported"),
            ("effects.ActionStep", "Done", "native-owned"),
            ("effects.ActionStep", "Request", "native-owned"),
            ("effects.Demand", "Force", "native-owned"),
            ("effects.Demand", "Invoke", "native-owned"),
            ("effects.ContextStep", "Request", "native-owned"),
            ("context_vm.Child", "Callback", "vm-owned"),
            ("vm.ReturnEntry", "Context", "vm-owned"),
            ("image.Callee", "Context", "mixed"),
            ("image.Ty", "Variable", "mixed"),
            ("boundary.runtime", "verified-startup", "mixed"),
            ("root.RootExecution", "OwnedAction", "vm-owned"), ("root.RootExecution", "Reference", "unsupported"),
            ("vm.Scratch", "Inline", "native-owned"), ("image.Entry", "ClosedAction", "vm-owned"),
            ("image.Instruction", "ForceBlock", "vm-owned"), ("image.Instruction", "ForceHostLeaf", "mixed"),
            ("image.Instruction", "RecoverScalarResult", "mixed"), ("image.Instruction", "Project", "mixed"),
            ("boundary.machine", "block-return", "vm-owned"), ("boundary.machine", "checked-call-handoff", "mixed"),
            ("boundary.factory-force", "local-producer", "vm-owned"),
            ("operation.CoreOp", "SysPid", "mixed"), ("operation.CoreOp", "SysArgs", "mixed"),
            ("operation.CoreOp", "ClockNow", "mixed"), ("operation.CoreOp", "ClockMonotonic", "mixed"),
            ("kernel.KernelFamily", "HostConstructor", "mixed"),
            ("hir.ExprKind", "Tuple", "mixed"),
            ("hir.Target", "Projection", "mixed"), ("value.V", "Record", "mixed"),
        ):
            self.assertEqual(rows[family, name]["owner"], owner, (family, name))

    def test_enum_reader_handles_payloads_trivia_and_last_variant(self):
        source = '''
        // enum X { Pretend }
        const TEXT: &str = r##"enum X { NotRust }"##;
        enum X<'a> {
            /* Pretend, /* nested , */ */
            #[doc = "a,b}"] A, B(&'a (One, Two)), C { nested: Vec<(One, Two)> },
            D
        }
        '''
        self.assertEqual(census.variants(census.tokens(source), "X"), {"A", "B", "C", "D"})
        for invalid in ("enum X { A = 1 }", "enum X { rows!() }", "enum X { A(u32] }",
                        "enum X { A, A }", "enum X {/* never closed }"):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                census.variants(census.tokens(invalid), "X")

    def test_only_the_reviewed_generic_heads_keep_existing_ownership(self):
        for name, variants in (
            ("Step", ("Done", "Call")), ("Resumed", ("Call", "Element")),
        ):
            members = f"{variants[0]}(Value), {variants[1]}(Callback<O>)"
            key = f"continuation.{name}"
            self.assertEqual(
                census.variants(census.tokens(f"enum {name}<O /* lease */ = ()> {{ {members} }}"), name, key),
                set(variants),
            )
            # Old revisions had no generic source header on these cursor types.
            plain = f"enum {name} {{ {variants[0]}, {variants[1]} }}"
            self.assertEqual(census.variants(census.tokens(plain), name, key), set(variants))
            for bad in ("<O = bool>", "<O: Copy = ()>", "<O = (), T>", "<T = ()>", "<'a>"):
                with self.subTest(name=name, bad=bad), self.assertRaisesRegex(
                        ValueError, f"unsupported generic header in {key}"):
                    census.variants(census.tokens(f"enum {name}{bad} {{ {members} }}"), name, key)

        # These use similar Rust tokens but must not borrow the Continuatio
        # exception. The existing VM scratch storage has its own signature.
        scratch = "enum Scratch<'a, T> { Inline(&'a mut [T]), Tracked(Vec<T>) }"
        self.assertEqual(census.variants(census.tokens(scratch), "Scratch", "vm.Scratch"),
                         {"Inline", "Tracked"})
        self.assertEqual(census.variants(census.tokens("enum Pair<'a, 'b,> { V(&'a &'b str) }"), "Pair"),
                         {"V"})
        for source, name, key in (
            ("enum Step<O = ()> { Call }", "Step", "stream.Step"),
            ("enum Resumed<O = ()> { Call }", "Resumed", "vm.Resumed"),
            ("enum Scratch<'a, T = ()> { Inline }", "Scratch", "vm.Scratch"),
            ("enum Owner<'a: 'b> { Call }", "Owner", "hir.Owner"),
            ("enum Owner<'a> where T: Copy { Call }", "Owner", "hir.Owner"),
        ):
            with self.subTest(key=key, source=source), self.assertRaisesRegex(
                    ValueError, "unsupported (?:generic |enum )header"):
                census.variants(census.tokens(source), name, key)

    def test_mutations_in_repository_sources_are_rejected(self):
        # Copies references only; do not write into the checkout under test.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for folder in ("src", "docs"):
                shutil.copytree(census.ROOT / folder, root / folder)
            def rejected(path, old, new, error):
                p = root / path
                before = p.read_text()
                self.assertIn(old, before)
                p.write_text(before.replace(old, new, 1))
                try:
                    with self.assertRaisesRegex(ValueError, error):
                        census.check(root)
                finally:
                    p.write_text(before)
            for path, old, new, error in (
                ("src/core/operation.rs", "pub enum CoreOp {", "pub enum CoreOp { NewKernel,", "unclassified.*NewKernel"),
                ("src/compiler/hir/node.rs", "pub enum ExprKind {", "pub enum ExprKind { NewExpr(u8),", "unclassified.*NewExpr"),
                ("src/compiler/hir/executable.rs", "enum Ty {", "enum Ty { UncheckedInstance,", "unclassified.*UncheckedInstance"),
                ("src/runtime/value/mod.rs", "enum Action {", "enum Action { NewPlan,", "unclassified.*NewPlan"),
                ("src/runtime/engine/contexts.rs", "enum ActionStep {",
                 "enum ActionStep { InventedVmResume,", "unclassified.*InventedVmResume"),
                ("src/runtime/engine/scalar_vm.rs", "enum Scratch<'a, T> {",
                 "enum Scratch<'a, T = ()> {", "unsupported generic header.*vm.Scratch"),
                ("src/cli/commands.rs", '[] => return execution_scope(backend, "repl", repl)',
                 '[] => return execution_scope(backend, "cli", repl)', "lost entry boundary interactive"),
                ("src/runtime/engine/host.rs", "initium::execute(&mut eval, image, &startup)",
                 "initium::assume_execution(&mut eval, image, &startup)", "lost runtime boundary verified-startup"),
                ("src/runtime/engine/host.rs", "scalar_vm::run_closed_root_action(",
                 "scalar_vm::assume_closed_root_action(", "lost runtime boundary force-closed-entry"),
                ("src/api/eval.rs", "pub fn run(", "pub fn launch() {}\npub fn run(", "unclassified.*launch"),
                ("src/compiler/hir/node.rs", "    Dictionary(Vec<(ExprId, ExprId)>),", "", "no longer present.*Dictionary"),
                ("src/compiler/hir/executable.rs", "Add | Sub", "Min | Add | Sub", "scalar-payload eligibility"),
                ("src/compiler/hir/kernel_call.rs", "CoreOp::ArrayMatMul | CoreOp::ArrayDot",
                 "CoreOp::Min | CoreOp::ArrayMatMul | CoreOp::ArrayDot", "native-site eligibility"),
                ("src/compiler/hir/kernel_call.rs", "CoreOp::Present | CoreOp::Absent",
                 "CoreOp::ActionPure | CoreOp::Present | CoreOp::Absent", "native-site eligibility"),
                ("src/compiler/hir/kernel_call.rs", "KernelFamily::ClosedOptional\n            }",
                 "KernelFamily::Dense\n            }", "closed-optional eligibility"),
                ("src/compiler/hir/kernel_call.rs",
                 "_ => return None,\n        };\n        let spec = crate::builtins::for_operation(operation)?;",
                 "_ => KernelFamily::Dense,\n        };\n        let spec = crate::builtins::for_operation(operation)?;",
                 "review native default"),
                ("src/runtime/backend.rs", "Self::Default => Self::Hir", "Self::Default => Self::Vm",
                 "review default/explicit route selection"),
                ("src/runtime/backend.rs", 'Self::Default if cfg!(feature = "vm-only-qualification")',
                 'Self::Default if cfg!(feature = "backend-audit")',
                 "review default/explicit route selection"),
                ("src/runtime/backend.rs", "Cell::new(None)", "Cell::new(Some(Request::Explicit(ExecutionBackend::Vm)))",
                 "review default/explicit route selection"),
                ("src/runtime/backend.rs", "matches!(REQUESTED.get(), Some(Request::Explicit(_)))",
                 "matches!(REQUESTED.get(), Some(Request::Legacy(_)))", "review default/explicit route selection"),
                ("src/runtime/engine/scalar_vm.rs", "ExecutionBackend::during_registrum(enabled, run)",
                 "ExecutionBackend::Preview.during(run)", "review default/explicit route selection"),
                ("src/runtime/engine/scalar_vm.rs", "if image.has_factory_forces()",
                 "if false", "review default/explicit route selection"),
                ("src/runtime/engine/scalar_vm.rs",
                 "if (site.operation == CoreOp::ArrayForm && site.family == KernelFamily::Dense)",
                 "if (site.operation == CoreOp::ArrayAxes && site.family == KernelFamily::Dense)",
                 "review default/explicit route selection"),
                ("src/cli/config.rs", '.is_some_and(|value| value == "1")',
                 '.is_none_or(|value| value == "1")', "review default/explicit route selection"),
                ("src/cli/config.rs", "backend.during(run)", "ExecutionBackend::Vm.during(run)",
                 "review default/explicit route selection"),
                ("src/runtime/engine/host.rs", "options.validate().map_err(Control::Fatal)?;", "",
                 "review default/explicit route selection"),
                ("src/runtime/engine/host.rs", "let vm_plan = if backend == ExecutionBackend::Vm",
                 "let vm_plan = if backend.requests_vm()", "review default/explicit route selection"),
                ("src/runtime/engine/host.rs", "let preview = if backend == ExecutionBackend::Preview",
                 "let preview = if true", "review default/explicit route selection"),
                ("src/runtime/engine/host.rs", "plan.remember();", "let _ = plan;",
                 "review default/explicit route selection"),
                ("src/runtime/engine/scalar_vm/executable_cache.rs", "Rc::ptr_eq(&plan.generation, generation)",
                 "true", "review default/explicit route selection"),
                ("src/compiler/hir/validate/mod.rs", "p.vm_plan.clear();", "",
                 "review default/explicit route selection"),
                ("src/runtime/engine/host.rs", "if let (None, RootExecution::Reference(entry)) = (unsupported, root)",
                 "if let (None, RootExecution::OwnedAction { source: entry, .. }) = (unsupported, root)",
                 "review default/explicit route selection"),
                ("src/runtime/engine/execution.rs", '"VM backend refused reference evaluator entry"',
                 '"VM fallback allowed"', "review default/explicit route selection"),
                ("src/runtime/engine/execution.rs", '"VM backend refused reference action execution"',
                 '"legacy action fallback allowed"', "review default/explicit route selection"),
                ("src/runtime/engine/execution.rs", '#[cfg(not(feature = "vm-only-qualification"))]\n    fn eval_kind(',
                 'fn eval_kind(', "review default/explicit route selection"),
                ("src/runtime/engine/host.rs", "if backend != ExecutionBackend::Vm",
                 "if backend == ExecutionBackend::Vm", "review default/explicit route selection"),
                ("src/runtime/engine/execution.rs", "fn execute_action(&mut self, v: V, span: Span)",
                 "fn execute_plan(&mut self, v: V, span: Span)", "review default/explicit route selection"),
                ("src/compiler/hir/executable/host_leaf.rs", "CoreOp::SysPid if node.ty",
                 "CoreOp::ReadLine if node.ty", "review guarded host leaf.*SysPid"),
                ("src/compiler/hir/executable/host_leaf.rs", "effect.guard != guard",
                 "effect.guard != HostCapability::FileRead", "review guarded host leaf.*effect.guard"),
                ("src/compiler/hir/executable/host_leaf.rs", "_ => return None,",
                 "CoreOp::ClockMonotonic => HostCapability::Clock, _ => return None,",
                 "review guarded host leaf.*ClockNow"),
                ("src/runtime/engine/host_leaf.rs", "native::apply_action(action, eval, span)",
                 "native::discard_action(action, eval, span)", "review guarded host leaf.*apply_action"),
                ("src/runtime/engine/host_leaf.rs", "Action::Context(_) | Action::Block { .. } | Action::DataFold(_) => return None,",
                 "Action::Context(_) | Action::Block { .. } | Action::DataFold(_) => CoreOp::IoRead,",
                 "review guarded host leaf.*DataFold"),
            ):
                with self.subTest(path=path, before=old):
                    rejected(path, old, new, error)


if __name__ == "__main__":
    unittest.main()
