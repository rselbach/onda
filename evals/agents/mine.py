"""Count recurring command diagnostics in local T3 history, without exporting text."""

import argparse
import re
import sqlite3
from collections import defaultdict
from contextlib import closing
from pathlib import Path

# Match output lines, including failures masked by later commands in a pipeline.
SIGNALS = {
    "empty settings": r".{0,200}verify-onda: line \d+: settings\[\*\]: unbound variable",
    "missing model": r"verify-onda: no dev model ",
    "busy": r"verify-onda: an Onda instance is already running",
    "missing status item": r"onda-driver: PID \d+ has no status item",
    "repeat capture": r"verify-onda: evidence already exists: .*\.png",
    "stale ID": r"error: element \[\d+\] (changed since|is not in the last)",
    "empty ID": r"error: a value is required for '--element",
    "unsupported press": r"error: performing press: the element does not support",
    "unsupported setting": r"(\w+: )?error: unsupported key ",
    "ls alias": r"error: invalid value .* for '--time <FIELD>'",
    "missing instructions": r"(rg|cat|head|ls): .*AGENTS\.md.*No such file",
    "unmatched glob": r"(zsh|\(eval\)):\d+: no matches found:",
    "unexpected argument": r"error: unexpected argument .* found",
    "blocked sleep": r"Error: Blocked: sleep",
    "cargo lock": r"[ \t]*Blocking waiting for file lock",
}
QUERY = """
SELECT projects.workspace_root, items.thread_id,
       json_extract(items.payload_json, '$.output')
FROM orchestration_v2_projection_turn_items AS items
JOIN orchestration_v2_projection_threads AS threads USING(thread_id)
JOIN projection_projects AS projects USING(project_id)
WHERE threads.deleted_at IS NULL AND projects.deleted_at IS NULL
  AND items.type = 'command_execution' AND items.updated_at < ?
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--before", default="2026-12-25T13:03:48.111Z",
                        help="UTC cutoff, defaulting to the original pre-eval snapshot")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2]
    path = Path.home() / ".t3/userdata/statev2.sqlite"
    counts = defaultdict(set)
    names = list(SIGNALS)
    lines = re.compile("^(?:" + "|".join(
        f"(?P<s{i}>{pattern})" for i, pattern in enumerate(SIGNALS.values())
    ) + ")", re.MULTILINE)
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as db:
        for workspace, thread, output in db.execute(QUERY, (args.before,)):
            if not isinstance(output, str):
                continue
            for match in lines.finditer(output):
                name = names[int(match.lastgroup[1:])]
                counts[name, "all"].add(thread)
                if workspace == str(root):
                    counts[name, "here"].add(thread)
    print("signal                      here   all")
    for name in SIGNALS:
        print(f"{name:26} {len(counts[name, 'here']):5} {len(counts[name, 'all']):5}")


if __name__ == "__main__":
    main()
