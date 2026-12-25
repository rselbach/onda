# Onda agent eval

Run from the repository root with Python 3.9+ and Git. The working tree is
the experiment. Keep the cases and grading fixed while editing the
[system prompt](system.md), [project rules](../../AGENTS.md),
[skill](../../.agents/skills/verify-onda/SKILL.md) or
[helper](../../.agents/skills/verify-onda/scripts/verify-onda).

## December 25 run

| Check | Baseline | Revised |
| --- | ---: | ---: |
| Helper assertions | 4/8 | 8/8 |
| Development choices | 36/48 | 45/48 |
| Development cases correct in all orders | 10/16 | 14/16 |
| Holdout choices | 9/15 | 11/15 |
| Holdout cases correct in all orders | 1/5 | 2/5 |

Prompt and skill changes alone reached 41/48 on development choices.
The revised workflow spends one extra model call per case to propose an
action before seeing choices. It still missed the failed launch hidden by
a pipeline twice (baseline once) and an empty glob once. The holdout also
exposed misses on reuse, missing logs and a missing dependency. Results on
the five variations were inspected before the final workflow change, so use
them as regression checks. The original fleet's success rate is unknown.

## Reproduce a tool failure

```sh
python3 -B evals/agents/replay.py --historical
python3 -B evals/agents/replay.py --baseline
python3 -B evals/agents/replay.py
python3 -B evals/agents/diagnostics.py
```

The first two commands should fail. Git needs the original commits locally.
The historical run uses macOS Bash 3.2 and the helper from `5564d5e`.
Launching without settings hit `settings[*]: unbound variable` in four
Onda threads. Commit `dbffa21` already fixed it.

The baseline uses `cc00f80`. The same tests run against the working tree
by default. [The replay](replay.py) runs the helper's Bash dispatcher with
temporary paths, a restricted PATH and [desktop fixtures](desktop.sh).
It stops launch at the point where the OS would open the app. No real
desktop, Keychain, microphone or running Onda process is needed.

| Recorded symptom | Onda threads | What the replay requires |
| --- | ---: | --- |
| Missing dev model | 5 | Explain the UI-only alternative before building or creating a run. |
| No status item | 6 | Wait through simulated startup and dispatch once. If it stays absent, fail with a diagnostic. |
| Screenshot name already used | 3 | Keep both takes and return the new path. |

The two status-item scenarios test possible causes of the same diagnostic.
A missing item can persist. A passing test for that condition means the
helper reports a blocked menu honestly. It does not establish a macOS fix.
Controls cover setup, empty settings, denied access and capture failure.

[Diagnostics](diagnostics.py) checks five original error signatures using
local tools and scratch files. A pass means the bad input still produces
the expected error. Missing tools are reported as skips. The settings case
uses `target/debug/onda-cli` from `cargo build -p onda-cli`.

## Evaluate decisions

Start a local Ollama instance with `qwen3:4b-instruct-2507-q4_K_M` available.
The runner uses loopback and never executes a proposed action.

```sh
python3 -B evals/agents/run.py --baseline
python3 -B evals/agents/run.py
```

The [baseline prompt](baseline.md) is a neutral reconstruction. It includes
the original skill and helper usage from Git. There was no project
AGENTS.md at that revision. The working prompt loads all three from disk.
These templates belong to this eval. They do not change provider defaults.
Historical provider instructions, private conversations and desktop state
are outside the replay.

Add a sanitized observation and three actions to [cases.json](cases.json).
Put the intended action first in the file. The runner hides case IDs and
the answer key. The [proposal prompt](preflight.md) sees only the task and
references. Its answer is reused across rotations. Empty that file to try
the working prompt without this step. The baseline always goes straight
to the choices. Each action occupies each letter once. The output
shows original action numbers, so `1 1 1` means a pass across all orders.
Invalid replies count as misses. Any miss exits nonzero. The three orders
measure position sensitivity and are correlated.

Keep [holdout.json](holdout.json) separate from tuning. Add unseen variations
before using a new score to claim the change generalizes. Only the final
choice is graded. Review the proposals printed on misses for incorrect
assumptions. Even a correct choice can follow a bad proposal.

## Refresh the evidence

```sh
python3 -B evals/agents/mine.py
```

This optional read-only scan uses the local T3 v2 SQLite projections.
It defaults to the start of the original eval to exclude replay output.
Pass `--before` with a later UTC timestamp to refresh. It counts each
diagnostic once per thread across all projects and separately for the
current checkout. A worktree with a different path may have zero local hits.
No messages, commands or identifiers are exported.

The original inventory covered 1,207 prior T3 threads across 39 projects,
including 170 in Onda. Local Codex, Claude and OpenCode records were
cross-checked separately because they can overlap with T3. No remote
environment was linked. The scan includes completed commands because
pipelines sometimes hide a failure. Logs can also contain deliberate
negative tests, repeated output, truncated text and sibling runs from the
same task. Confirm a candidate against its input and recovery before adding
a case. Treat lock waits, deliberate refusals and search misses as context.
