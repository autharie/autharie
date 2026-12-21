#!/usr/bin/env python3
"""Refuses a change that drops a table or a column along with the code using it.

The migration runs while the previous control plane still serves, so that code
is still running when the name disappears. The rule, and what to do instead, is
in libs/autharie-core/migrations/README.md.

    scripts/check-migration-drops.py <base> [<head>]
"""

import re
import subprocess
import sys

MIGRATIONS = "libs/autharie-core/migrations"
CODE = ["libs", "apps", f":(exclude){MIGRATIONS}", ":(exclude)**/tests/**", ":(exclude)**/tests.rs"]
RULE = f"{MIGRATIONS}/README.md, 'Removing a table or a column'"

NAME = r'(?:"?\w+"?\.)?"?(\w+)"?'
DROP_TABLE = re.compile(r"^\s*DROP\s+TABLE\s+(?:IF\s+EXISTS\s+)?(.+?)(?:\s+(?:CASCADE|RESTRICT))?\s*$", re.I | re.S)
ALTER_TABLE = re.compile(rf"^\s*ALTER\s+TABLE\s+(?:IF\s+EXISTS\s+)?(?:ONLY\s+)?{NAME}\s", re.I)
DROP_COLUMN = re.compile(r'\bDROP\s+COLUMN\s+(?:IF\s+EXISTS\s+)?"?(\w+)"?', re.I)
EXEMPTION = re.compile(r"^--[ \t]*drop-is-safe:[ \t]*(\S.*)$", re.M)


def git(*args, ok=(0,)):
    run = subprocess.run(["git", *args], capture_output=True, text=True)
    if run.returncode not in ok:
        sys.exit(f"git {' '.join(args)} failed: {run.stderr.strip()}")
    return run.stdout


def dropped(sql):
    """The (table, column) pairs a migration drops, column None for a table."""
    sql = re.sub(r"--[^\n]*|/\*.*?\*/", " ", sql, flags=re.S)
    for statement in sql.split(";"):
        if tables := DROP_TABLE.match(statement):
            for table in tables[1].split(","):
                yield re.fullmatch(NAME, table.strip())[1], None
        elif altered := ALTER_TABLE.match(statement):
            for column in DROP_COLUMN.findall(statement):
                yield altered[1], column


def uses(commit, name):
    """How many times each code file of a commit has the name, as a whole word."""
    prefix = f"{commit}:"
    counts = {}
    # 1 is git grep's way of saying it found nothing.
    for line in git("grep", "-Iow", "-e", name, commit, "--", *CODE, ok=(0, 1)).splitlines():
        path = line.removeprefix(prefix).split(":", 1)[0]
        counts[path] = counts.get(path, 0) + 1
    return counts


def removed_uses(base, head, table, column):
    before, after = uses(base, column or table), uses(head, column or table)
    # A column name such as `status` is everywhere: only the files that also
    # name its table can be reading this one.
    files = before.keys() & uses(base, table).keys()
    return sorted(path for path in files if after.get(path, 0) < before[path])


def main(base, head="HEAD"):
    base = git("merge-base", base, head).strip()
    head = git("rev-parse", f"{head}^{{commit}}").strip()
    added = git("diff", "--name-only", "--diff-filter=AR", base, head, "--", f"{MIGRATIONS}/*.sql").split()
    failed = False

    for migration in (path for path in added if not path.endswith(".down.sql")):
        sql = git("show", f"{head}:{migration}")
        exemption = EXEMPTION.search(sql)
        for table, column in dropped(sql):
            name = f"{table}.{column}" if column else table
            files = removed_uses(base, head, table, column)
            if not files:
                print(f"{migration}: drops {name}, which no code stops using here")
            elif exemption:
                print(f"{migration}: drops {name}, declared safe: {exemption[1]}")
            else:
                failed = True
                print(
                    f"::error file={migration}::{name} is dropped in the change that stops using it"
                    f" ({', '.join(files)}). The running control plane still uses it when the"
                    f" migration runs. Drop it in a later release: see {RULE}."
                )

    if not added:
        print("no migration is added")
    return failed


if __name__ == "__main__":
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    sys.exit(main(*sys.argv[1:]))
