# Working on Onda

Sharing code across platforms is the #1 imperative. By default, implement
everything cross-platform in Blood. OS-specific code is inevitable, but keep
it to the minimal amount strictly necessary to support a feature.

Check the working tree and both staged and unstaged changes before editing
and before handoff. Other builds and edits can be in progress. Leave them
alone. Wait on the existing command session for build locks. Check the
result before starting more work against the same target directory.

Use one test filter per Cargo invocation. Check that the intended tests ran.
For optional files use discovery (`rg --files --hidden` with quoted globs,
or `find` with a quoted pattern). An unmatched shell glob can abort a
command before it starts. Keep real errors visible.

For desktop proof, follow [.agents/skills/verify-onda/SKILL.md](.agents/skills/verify-onda/SKILL.md).
Use a scratch run. Check launch success before driving it. Distinguish
the path exercised from any blocked entry points in the report.

After changing the verification helper, run `python3 -B evals/agents/replay.py`.
For instruction changes, see [the decision eval](evals/agents/README.md).

When a real bug or runtime failure slips past existing checks, fix the root
cause and also tighten the `verify-onda` skill, helper checks, deterministic
tests, or eval cases so the same class of issue is caught earlier next time.
