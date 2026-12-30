"""Report only the configured provider consent flag. Requires Python 3.11+."""

import argparse
import sys
import tomllib


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("config", help="Path to the intended node's icn.toml")
    args = parser.parse_args()
    try:
        with open(args.config, "rb") as file:
            table = tomllib.load(file).get("compute", {})
        if not isinstance(table, dict):
            raise ValueError
        flag = table.get("accept_tasks", False)
        if not isinstance(flag, bool):
            raise ValueError
    except (OSError, ValueError, RecursionError, OverflowError):
        # Parser errors may include private configuration values.
        print("Unknown. Check file access, TOML syntax and the compute.accept_tasks "
              "boolean. Running state unknown.", file=sys.stderr)
        return 2

    if flag:
        print("File setting ON. This node may accept work from other identities "
              "across all contexts. To withdraw, set compute.accept_tasks to false "
              "and restart icnd.")
    else:
        print("File setting OFF. This file gives no permission to accept peer tasks. "
              "The node's own identity can still submit work.")
    print("Running state unknown. Verify the daemon loaded this file after restart. "
          "Check existing tasks separately.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
