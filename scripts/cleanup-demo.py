#!/usr/bin/env python
import argparse
import sys
from pathlib import Path

from lib.paths import REPO_ROOT


def _clean_files(files: list[Path], *, what_if: bool) -> tuple[int, int]:
    count = 0
    recovered = 0
    for file in files:
        if not file.is_file():
            continue
        size = file.stat().st_size
        if what_if:
            print(f"  [what-if] would delete: {file.relative_to(REPO_ROOT)} ({size} B)")
        else:
            file.unlink(missing_ok=True)
        count += 1
        recovered += size
    return count, recovered


def clean_diagnostic_files(*, what_if: bool) -> tuple[int, int]:
    """Clean .ai/diagnose/*.md files."""
    dir_path = REPO_ROOT / ".ai" / "diagnose"
    if not dir_path.exists():
        return 0, 0
    return _clean_files(sorted(dir_path.glob("*.md")), what_if=what_if)


def clean_evaluation_files(*, what_if: bool) -> tuple[int, int]:
    """Clean .ai/eval/*demo-eval.md files (except demo-eval-summary.md)."""
    dir_path = REPO_ROOT / ".ai" / "eval"
    if not dir_path.exists():
        return 0, 0
    targets = [
        file
        for file in sorted(dir_path.glob("*demo-eval.md"))
        if file.name != "demo-eval-summary.md"
    ]
    return _clean_files(targets, what_if=what_if)


def clean_unified_logs(*, what_if: bool) -> tuple[int, int]:
    """Clean demo/test-results/unified-logs/*.log, *-network.json and *-route.json files."""
    dir_path = REPO_ROOT / "demo" / "test-results" / "unified-logs"
    if not dir_path.exists():
        return 0, 0
    targets: list[Path] = []
    for pattern in ("*.log", "*-network.json", "*-route.json"):
        targets.extend(sorted(dir_path.glob(pattern)))
    return _clean_files(targets, what_if=what_if)


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Cleanup rebuildable demo unified logs (preserves .ai evidence unless --include-evidence is set)"
    )
    parser.add_argument(
        "--what-if",
        action="store_true",
        dest="what_if",
        help="Dry run: show what would be deleted without actually deleting",
    )
    parser.add_argument(
        "--include-evidence",
        action="store_true",
        help="Also delete .ai/diagnose/*.md and .ai/eval/*demo-eval.md",
    )
    args = parser.parse_args()

    total_count = 0
    total_bytes = 0

    c, b = clean_unified_logs(what_if=args.what_if)
    total_count += c
    total_bytes += b

    if args.include_evidence:
        for fn in (clean_diagnostic_files, clean_evaluation_files):
            c, b = fn(what_if=args.what_if)
            total_count += c
            total_bytes += b

    kb = round(total_bytes / 1024, 2)
    if args.what_if:
        print(f"WHAT-IF SUMMARY: would delete {total_count} files (~{kb} KB)")
    else:
        print(f"Cleanup completed: deleted {total_count} files (~{kb} KB)")

    return 0


if __name__ == "__main__":
    sys.exit(main())
