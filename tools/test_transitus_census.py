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
            ("hir.ExprKind", "Recover", "mixed"), ("hir.ExprKind", "Dictionary", "unsupported"),
            ("operation.CoreOp", "Fold", "mixed"), ("operation.CoreOp", "Add", "native-owned"),
            ("image.Entry", "Scalar", "mixed"), ("image.Binding", "Formal", "mixed"), ("image.Instruction", "Constant", "mixed"),
            ("operation.CoreOp", "ArrayDot", "native-owned"), ("image.Instruction", "Jump", "vm-owned"),
            ("operation.CoreOp", "ArrayAxes", "native-owned"), ("operation.CoreOp", "ArrayRavel", "native-owned"),
            ("kernel.KernelFamily", "ClosedOptional", "native-owned"), ("value.V", "Optional", "mixed"),
            ("operation.CoreOp", "Present", "native-owned"), ("operation.CoreOp", "Unwrap", "native-owned"),
            ("operation.CoreOp", "Has", "native-owned"), ("operation.CoreOp", "ActionPure", "unsupported"),
            ("value.Action", "IoRead", "unsupported"), ("api.host", "run_admitted_in_host", "mixed"),
            ("repl.Expression", "Schema", "unsupported"), ("boundary.runtime", "force-entry", "unsupported"),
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
                ("src/runtime/value/mod.rs", "enum Action {", "enum Action { NewPlan,", "unclassified.*NewPlan"),
                ("src/api/eval.rs", "pub fn run(", "pub fn launch() {}\npub fn run(", "unclassified.*launch"),
                ("src/compiler/hir/node.rs", "    Dictionary(Vec<(ExprId, ExprId)>),", "", "no longer present.*Dictionary"),
                ("src/compiler/hir/executable.rs", "Add | Sub", "Min | Add | Sub", "scalar-payload eligibility"),
                ("src/compiler/hir/kernel_call.rs", "CoreOp::ArrayMatMul | CoreOp::ArrayDot",
                 "CoreOp::Min | CoreOp::ArrayMatMul | CoreOp::ArrayDot", "native-site eligibility"),
                ("src/compiler/hir/kernel_call.rs", "CoreOp::Present | CoreOp::Has",
                 "CoreOp::ActionPure | CoreOp::Present | CoreOp::Has", "native-site eligibility"),
                ("src/compiler/hir/kernel_call.rs", "CoreOp::Has | CoreOp::Unwrap => KernelFamily::ClosedOptional",
                 "CoreOp::Has | CoreOp::Unwrap => KernelFamily::Dense", "closed-optional eligibility"),
                ("src/compiler/hir/kernel_call.rs", "_ => return None,", "_ => KernelFamily::Dense,",
                 "review native default"),
                ("src/runtime/engine/scalar_vm.rs", "Cell::new(false)", "Cell::new(true)", "review default"),
                ("src/runtime/engine/scalar_vm.rs", "if !ENABLED.get()", "if ENABLED.get()", "review default"),
                ("src/cli/config.rs", '.is_some_and(|value| value == "1")',
                 '.is_none_or(|value| value == "1")', "review default"),
                ("src/cli/config.rs", "with_registrum(registrum, run)", "with_registrum(true, run)",
                 "review default"),
                ("src/runtime/engine/execution.rs", "fn execute_action(", "fn execute_plan(", "lost evidence"),
            ):
                with self.subTest(path=path, before=old):
                    rejected(path, old, new, error)


if __name__ == "__main__":
    unittest.main()
