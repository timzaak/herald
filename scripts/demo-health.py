#!/usr/bin/env python
"""Demo environment Doctor: verify services, auth, and code fingerprint without mutating state."""

import argparse
import json
import sys

from lib import demo_env


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Check Demo environment health, default admin auth, and code drift"
    )
    parser.add_argument(
        "--backend-only",
        action="store_true",
        help="Skip frontend reachability check",
    )
    parser.add_argument(
        "--skip-auth",
        action="store_true",
        help="Skip default admin login probe",
    )
    parser.add_argument(
        "--skip-fingerprint",
        action="store_true",
        help="Skip workspace backend/frontend code drift check",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="Print machine-readable JSON summary",
    )
    args = parser.parse_args()

    status = demo_env.check_environment_health(require_frontend=not args.backend_only)

    auth_ok = True
    if not args.skip_auth and status.services.get("backend") == "healthy":
        auth_ok = demo_env.check_default_admin_credentials()
        status.add_service("admin_auth", "healthy" if auth_ok else "failed")
        if not auth_ok:
            status.add_error("Default admin login probe failed (credentials or seed data polluted)")

    fp_ok = True
    if not args.skip_fingerprint:
        fp_ok = demo_env.check_runtime_fingerprint(status)

    overall_healthy = status.healthy and auth_ok and fp_ok

    if args.json:
        print(
            json.dumps(
                {
                    "healthy": overall_healthy,
                    "services": status.services,
                    "errors": status.errors,
                },
                ensure_ascii=False,
                indent=2,
            )
        )
    else:
        print(f"Demo Doctor: {'HEALTHY' if overall_healthy else 'UNHEALTHY'}")
        for name, state in status.services.items():
            print(f"  {name}: {state}")
        if status.errors:
            print("Errors:")
            for err in status.errors:
                print(f"  - {err}")

    return 0 if overall_healthy else 1


if __name__ == "__main__":
    sys.exit(main())
