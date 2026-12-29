#!/usr/bin/env python3
"""Select backend workspace crates to test from a git diff using cargo metadata."""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from collections import deque
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parent.parent
BACKEND_ROOT = REPO_ROOT / "backend"
BACKEND_MANIFEST = BACKEND_ROOT / "Cargo.toml"

# Changes to these exact paths always trigger a full workspace test run.
FULL_TRIGGER_FILES = frozenset(
    {
        "backend/Cargo.toml",
        "backend/Cargo.lock",
        "backend/.config/nextest.toml",
        "backend/rust-toolchain",
        "backend/rust-toolchain.toml",
        ".github/workflows/ci.yml",
        ".github/workflows/backend-test.yml",
        "scripts/backend-test.py",
        "scripts/test-start.py",
        "scripts/test-stop.py",
        "scripts/ci-select-crates.py",
    }
)

# Changes under these prefixes always trigger a full workspace test run.
# `backend/app/migrations/` is loaded by `test-db` and embedded by `api` without
# a Cargo dependency edge on `herald-app`.
FULL_TRIGGER_PREFIXES = (
    "backend/.cargo/",
    "backend/app/migrations/",
)

# Crates whose test suites are large enough to require full 20-way sharding.
HEAVY_CRATES = frozenset({"herald-api", "herald-integration-tests", "herald-infra"})

FULL_SHARDS = 20
SINGLE_SHARD = 1


@dataclass(frozen=True)
class SelectionResult:
    mode: str  # "none" | "selected" | "full"
    packages: list[str]
    shards: int
    reason: str
    touched_crates: list[str]


def normalize_path(path: str) -> str:
    norm = path.replace("\\", "/")
    while norm.startswith("./"):
        norm = norm[2:]
    return norm


def is_doc_file(path: str) -> bool:
    norm = normalize_path(path)
    return norm.endswith(".md") or norm.startswith("docs/") or norm == "LICENSE"


def is_full_trigger(path: str) -> bool:
    norm = normalize_path(path)
    if norm in FULL_TRIGGER_FILES:
        return True
    return any(norm.startswith(prefix) for prefix in FULL_TRIGGER_PREFIXES)


def load_cargo_metadata(manifest_path: Path = BACKEND_MANIFEST) -> dict[str, Any]:
    result = subprocess.run(
        [
            "cargo",
            "metadata",
            "--manifest-path",
            str(manifest_path),
            "--no-deps",
            "--format-version",
            "1",
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        raise RuntimeError(
            f"cargo metadata failed (exit {result.returncode}): {result.stderr.strip()}"
        )
    return json.loads(result.stdout)


def build_dependency_maps(
    metadata: dict[str, Any], repo_root: Path = REPO_ROOT
) -> tuple[dict[str, str], dict[str, set[str]], dict[str, set[str]]]:
    """Build directory->crate, crate->reverse-dependents, and external-dir->crates maps.

    Returns:
      - crate_dirs: {"backend/api-oauth": "herald-api-oauth", ...}
      - reverse_deps: {"herald-api-oauth": {"herald-api", ...}, ...}
      - external_path_deps: {"sdk/rust": {"herald-integration-tests"}, ...}
    """
    workspace_packages: dict[str, dict[str, Any]] = {
        pkg["name"]: pkg for pkg in metadata["packages"]
    }
    workspace_names = set(workspace_packages.keys())
    resolved_root = repo_root.resolve()

    crate_dirs: dict[str, str] = {}
    reverse_deps: dict[str, set[str]] = {name: set() for name in workspace_names}
    external_path_deps: dict[str, set[str]] = {}

    for name, pkg in workspace_packages.items():
        manifest_dir = Path(pkg["manifest_path"]).resolve().parent
        try:
            rel_dir = manifest_dir.relative_to(resolved_root).as_posix()
        except ValueError:
            continue
        crate_dirs[rel_dir] = name

        for dep in pkg.get("dependencies", []):
            dep_name = dep["name"]
            if dep_name in workspace_names:
                reverse_deps[dep_name].add(name)
            elif dep.get("path"):
                ext_dir = Path(dep["path"]).resolve()
                try:
                    ext_rel = ext_dir.relative_to(resolved_root).as_posix()
                except ValueError:
                    continue
                external_path_deps.setdefault(ext_rel, set()).add(name)

    return crate_dirs, reverse_deps, external_path_deps


def compute_reverse_closure(
    seeds: set[str], reverse_deps: dict[str, set[str]]
) -> list[str]:
    visited = set(seeds)
    queue = deque(seeds)
    while queue:
        current = queue.popleft()
        for dependent in reverse_deps.get(current, ()):
            if dependent not in visited:
                visited.add(dependent)
                queue.append(dependent)
    return sorted(visited)


def match_prefix_dir(path: str, dir_map: dict[str, Any]) -> str | None:
    """Return the longest matching directory key for `path`, or None."""
    norm = normalize_path(path)
    best: str | None = None
    for prefix in dir_map:
        if norm == prefix or norm.startswith(f"{prefix}/"):
            if best is None or len(prefix) > len(best):
                best = prefix
    return best


def classify_changed_files(
    changed_files: list[str],
    crate_dirs: dict[str, str],
    reverse_deps: dict[str, set[str]],
    external_path_deps: dict[str, set[str]],
) -> SelectionResult:
    files = [normalize_path(f.strip()) for f in changed_files if f.strip()]
    if not files:
        return SelectionResult(
            mode="none",
            packages=[],
            shards=SINGLE_SHARD,
            reason="no changed files",
            touched_crates=[],
        )

    full_reasons: list[str] = []
    touched: set[str] = set()
    all_docs = True

    for path in files:
        if is_full_trigger(path):
            full_reasons.append(path)
            all_docs = False
            continue

        if is_doc_file(path):
            continue

        all_docs = False

        crate_dir = match_prefix_dir(path, crate_dirs)
        if crate_dir is not None:
            touched.add(crate_dirs[crate_dir])
            continue

        ext_dir = match_prefix_dir(path, external_path_deps)
        if ext_dir is not None:
            touched.update(external_path_deps[ext_dir])
            continue

        # Fail safe: any unrecognized file under backend/ triggers full run.
        if path.startswith("backend/"):
            full_reasons.append(f"unmapped backend path: {path}")

    if full_reasons:
        return SelectionResult(
            mode="full",
            packages=[],
            shards=FULL_SHARDS,
            reason=f"full trigger ({', '.join(sorted(full_reasons)[:5])})",
            touched_crates=sorted(touched),
        )

    if all_docs:
        return SelectionResult(
            mode="none",
            packages=[],
            shards=SINGLE_SHARD,
            reason="docs-only change",
            touched_crates=[],
        )

    if not touched:
        return SelectionResult(
            mode="none",
            packages=[],
            shards=SINGLE_SHARD,
            reason="no backend crate affected",
            touched_crates=[],
        )

    closure = compute_reverse_closure(touched, reverse_deps)
    shards = FULL_SHARDS if any(p in HEAVY_CRATES for p in closure) else SINGLE_SHARD
    return SelectionResult(
        mode="selected",
        packages=closure,
        shards=shards,
        reason=(
            f"touched {len(touched)} crate(s), "
            f"reverse closure {len(closure)} crate(s)"
        ),
        touched_crates=sorted(touched),
    )


def git_changed_files(base: str, head: str, repo_root: Path = REPO_ROOT) -> list[str]:
    result = subprocess.run(
        ["git", "diff", "--name-only", f"{base}...{head}"],
        cwd=repo_root,
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        # Fallback to two-dot diff if merge-base is unavailable (e.g. shallow clone).
        result = subprocess.run(
            ["git", "diff", "--name-only", base, head],
            cwd=repo_root,
            capture_output=True,
            text=True,
            check=False,
        )
    if result.returncode != 0:
        raise RuntimeError(
            f"git diff failed (exit {result.returncode}): {result.stderr.strip()}"
        )
    return [line.strip() for line in result.stdout.splitlines() if line.strip()]


def write_github_output(output_path: Path, selection: SelectionResult) -> None:
    lines = [
        f"mode={selection.mode}",
        f"packages={' '.join(selection.packages)}",
        f"shards={selection.shards}",
        f"reason={selection.reason}",
        f"touched_crates={' '.join(selection.touched_crates)}",
    ]
    with output_path.open("a", encoding="utf-8") as fh:
        for line in lines:
            fh.write(f"{line}\n")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", help="Base git ref for diff")
    parser.add_argument("--head", default="HEAD", help="Head git ref for diff")
    parser.add_argument(
        "--files",
        nargs="*",
        help="Explicit list of changed repo-relative file paths (skips git diff)",
    )
    parser.add_argument(
        "--github-output",
        type=Path,
        help="Path to $GITHUB_OUTPUT to append mode/packages/shards/reason",
    )
    args = parser.parse_args(argv)

    if args.files is not None:
        changed = args.files
    elif args.base:
        changed = git_changed_files(args.base, args.head)
    else:
        parser.error("Provide either --base or --files")

    metadata = load_cargo_metadata()
    crate_dirs, reverse_deps, external_path_deps = build_dependency_maps(metadata)
    selection = classify_changed_files(
        changed, crate_dirs, reverse_deps, external_path_deps
    )

    if args.github_output is not None:
        write_github_output(args.github_output, selection)

    print(json.dumps(asdict(selection), indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
