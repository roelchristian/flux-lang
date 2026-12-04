import copy
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from embedding_receipt import SCHEMA, check_probe, prove_detail, series
from fixtures import MANIFEST, load_fixtures, render_fixture


class ManifestTests(unittest.TestCase):
    def test_fixtures_pin_source_and_independent_output(self):
        fixtures = load_fixtures()
        self.assertEqual(fixtures["closed-root"].status, 42)
        self.assertEqual(fixtures["stream-returned-formal"].stdout, b"before\n[2 3 4]\nafter\n")
        self.assertEqual(fixtures["render-heavy"].stdout, render_fixture("render-heavy")[1])
        self.assertEqual(fixtures["render-free"].stdout, b"")
        self.assertEqual(fixtures["render-heavy"].source.splitlines()[0],
                         fixtures["render-free"].source.splitlines()[0])

    def test_hash_drift_rejects_fixtures(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "manifest.json"
            text = MANIFEST.read_text()
            start = text.index('"source_sha256": "') + len('"source_sha256": "')
            path.write_text(text[:start] + "z" + text[start + 1:])
            with self.assertRaisesRegex(ValueError, "hash drift"):
                load_fixtures(path)


def detail(warm):
    return {
        "retained_executable_plans": 1,
        "executable_cache_hits": int(warm),
        "executable_cache_misses": int(not warm),
        "executable_lowering_attempts": int(not warm),
        "executable_verification_attempts": int(not warm),
        "executable_lowering_ns": 0,
        "executable_verification_ns": 0,
        "runtime_startup_ns": 0,
        "root_execution_ns": 5,
        "executable_admission_ns": 2,
    }


def report(mode):
    return {
        "schema": SCHEMA, "release": "T.C.01", "backend": "vm", "optimize": True,
        "route": "reuse", "mode": mode, "batch_size": 2,
        "batch": {
            "graph_retained_across_calls": True,
            "admitted_graph_shape": {"expression_nodes": 3, "definition_groups": 0,
                                     "definitions": 0, "constructors": 0},
            "initial_frontend": {"parse_ns": 0, "prepare_ns": 0, "resolve_ns": 0,
                                 "infer_ns": 0, "elaborate_ns": 0},
            "seed_execution_excluded": None,
            "calls": [
                {"call": i, "state": state, "raw_hir_admission_ns": None, "clone_ns": None,
                 "execution": {"status": 42, "checked_stdout_bytes": 0, "eval_ns": 123,
                               "detail": detail(warm=i == 2) if mode == "detail" else None}}
                for i, state in enumerate(("cold_prepared", "warm_prepared"), 1)
            ],
        },
    }


class ReceiptTests(unittest.TestCase):
    def validate(self, row):
        return check_probe(row, backend="vm", policy=1, route="reuse", mode=row["mode"], count=2,
                           fixture=load_fixtures()["closed-root"])

    def test_same_graph_goes_from_miss_to_hit_and_zero_time_is_measured(self):
        self.validate(report("detail"))
        self.validate(report("plain"))
        bad = report("detail")
        bad["batch"]["calls"][1]["execution"]["detail"] = detail(warm=False)
        with self.assertRaisesRegex(ValueError, "unexpected cache state"):
            self.validate(bad)
        malformed = detail(warm=False)
        del malformed["executable_verification_ns"]
        with self.assertRaisesRegex(ValueError, "incomplete embedding phase"):
            prove_detail(malformed, backend="vm", warm=False)

    def test_plain_route_rejects_instrumentation_and_wrong_authored_exit(self):
        row = report("plain")
        changed = copy.deepcopy(row)
        changed["batch"]["calls"][0]["execution"]["status"] = 0
        with self.assertRaisesRegex(ValueError, "golden"):
            self.validate(changed)
        row["batch"]["calls"][0]["execution"]["detail"] = detail(warm=False)
        with self.assertRaisesRegex(ValueError, "internal observers"):
            self.validate(row)

    def test_pair_series_retains_incomplete_arm(self):
        calls = iter((1, 2, 3))

        def sample(_):
            try:
                return next(calls)
            except StopIteration:
                raise RuntimeError("failed process")

        out = series(sample, 4, False, {"A": "hir", "B": "vm"})
        self.assertEqual(out["pairs"], [{"pair": 1, "order": "AB", "A": 1, "B": 2}])
        self.assertEqual(out["partial"], {"pair": 2, "order": "BA", "B": 3})
        self.assertEqual(out["failed_arm"], "A")


if __name__ == "__main__":
    unittest.main()
