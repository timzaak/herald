#!/usr/bin/env python
"""Full backend acceptance wrapper: delegates to backend-test.py so DDL guard and test containers always run."""

import subprocess
import sys
import time

from lib.paths import REPO_ROOT


def main() -> int:
    start = time.time()
    cmd = [sys.executable, str(REPO_ROOT / "scripts" / "backend-test.py"), *sys.argv[1:]]
    result = subprocess.run(cmd, cwd=REPO_ROOT)
    if result.returncode != 0:
        return result.returncode

    elapsed = int(time.time() - start)
    print(f"Backend Acceptance: PASSED ({elapsed}s)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
