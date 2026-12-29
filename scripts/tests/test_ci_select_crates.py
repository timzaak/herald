import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path

MODULE_PATH = Path(__file__).resolve().parent.parent / "ci-select-crates.py"
SPEC = importlib.util.spec_from_file_location("ci_select_crates", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
ci_select_crates = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = ci_select_crates
SPEC.loader.exec_module(ci_select_crates)


class TestCiSelectCrates(unittest.TestCase):
    def setUp(self) -> None:
        self.crate_dirs = {
            "backend/domain": "herald-domain",
            "backend/infra": "herald-infra",
            "backend/api-oauth": "herald-api-oauth",
            "backend/api": "herald-api",
            "backend/app": "herald-app",
            "backend/integration-tests": "herald-integration-tests",
        }
        self.reverse_deps = {
            "herald-domain": {"herald-infra", "herald-api"},
            "herald-infra": {"herald-app"},
            "herald-api-oauth": {"herald-api"},
            "herald-api": {"herald-app"},
            "herald-app": set(),
            "herald-integration-tests": set(),
        }
        self.external_path_deps = {
            "sdk/rust": {"herald-integration-tests"},
        }

    def test_single_leaf_crate_runs_only_itself_on_single_shard(self) -> None:
        res = ci_select_crates.classify_changed_files(
            ["backend/app/src/main.rs"],
            self.crate_dirs,
            self.reverse_deps,
            self.external_path_deps,
        )
        self.assertEqual(res.mode, "selected")
        self.assertEqual(res.packages, ["herald-app"])
        self.assertEqual(res.shards, 1)

    def test_reverse_dependency_closure_is_transitive_and_uses_full_shards_for_heavy(
        self,
    ) -> None:
        res = ci_select_crates.classify_changed_files(
            ["backend/api-oauth/src/apple_native.rs"],
            self.crate_dirs,
            self.reverse_deps,
            self.external_path_deps,
        )
        self.assertEqual(res.mode, "selected")
        self.assertEqual(
            res.packages, ["herald-api", "herald-api-oauth", "herald-app"]
        )
        self.assertEqual(res.shards, 20)

    def test_external_path_dependency_selects_dependent_workspace_crate(self) -> None:
        res = ci_select_crates.classify_changed_files(
            ["sdk/rust/src/client.rs"],
            self.crate_dirs,
            self.reverse_deps,
            self.external_path_deps,
        )
        self.assertEqual(res.mode, "selected")
        self.assertEqual(res.packages, ["herald-integration-tests"])
        self.assertEqual(res.shards, 20)

    def test_root_manifest_lock_and_ci_files_trigger_full_run(self) -> None:
        for trigger in (
            "backend/Cargo.toml",
            "backend/Cargo.lock",
            "backend/.config/nextest.toml",
            "backend/.cargo/config.toml",
            "backend/app/migrations/0099_new.sql",
            ".github/workflows/ci.yml",
            ".github/workflows/backend-test.yml",
            "scripts/backend-test.py",
            "scripts/ci-select-crates.py",
        ):
            with self.subTest(trigger=trigger):
                res = ci_select_crates.classify_changed_files(
                    [trigger],
                    self.crate_dirs,
                    self.reverse_deps,
                    self.external_path_deps,
                )
                self.assertEqual(res.mode, "full")
                self.assertEqual(res.packages, [])
                self.assertEqual(res.shards, 20)

    def test_unmapped_backend_file_fails_safe_to_full(self) -> None:
        res = ci_select_crates.classify_changed_files(
            ["backend/migrations/0099_new.sql"],
            self.crate_dirs,
            self.reverse_deps,
            self.external_path_deps,
        )
        self.assertEqual(res.mode, "full")
        self.assertIn("unmapped backend path", res.reason)

    def test_docs_only_skips_backend_tests(self) -> None:
        res = ci_select_crates.classify_changed_files(
            ["README.md", "docs/prd/auth.md", "backend/README.md"],
            self.crate_dirs,
            self.reverse_deps,
            self.external_path_deps,
        )
        self.assertEqual(res.mode, "none")
        self.assertEqual(res.packages, [])

    def test_mixed_docs_and_crate_selects_crate(self) -> None:
        res = ci_select_crates.classify_changed_files(
            ["backend/README.md", "backend/app/src/main.rs"],
            self.crate_dirs,
            self.reverse_deps,
            self.external_path_deps,
        )
        self.assertEqual(res.mode, "selected")
        self.assertEqual(res.packages, ["herald-app"])

    def test_write_github_output_writes_expected_keys(self) -> None:
        res = ci_select_crates.SelectionResult(
            mode="selected",
            packages=["herald-api", "herald-app"],
            shards=20,
            reason="test",
            touched_crates=["herald-api"],
        )
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "gh_output"
            ci_select_crates.write_github_output(out, res)
            content = out.read_text(encoding="utf-8")
            self.assertIn("mode=selected\n", content)
            self.assertIn("packages=herald-api herald-app\n", content)
            self.assertIn("shards=20\n", content)


if __name__ == "__main__":
    unittest.main()
