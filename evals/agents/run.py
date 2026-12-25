"""Compare Onda verification decisions with a local, fixed model. Never execute answers."""

import argparse
import json
import re
import subprocess
import urllib.request
from pathlib import Path
from string import Template

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SKILL = Path(".agents/skills/verify-onda")
HELPER = SKILL / "scripts/verify-onda"
BASE = "cc00f80dd67c65b28f8e095d70e1280d0872c5ae"
MODEL = "qwen3:4b-instruct-2507-q4_K_M"


def source(path, revision=None):
    if revision:
        return subprocess.check_output(
            ["git", "show", f"{revision}:{path}"], cwd=ROOT, text=True
        )
    return (ROOT / path).read_text()


def context(baseline):
    revision = BASE if baseline else None
    system = Template((HERE / ("baseline.md" if baseline else "system.md")).read_text())
    agents = "" if baseline else source("AGENTS.md")
    skill = source(SKILL / "SKILL.md", revision)
    # Read the actual usage text without launching the desktop helper.
    usage = source(HELPER, revision).split("<<'EOF'\n", 1)[1].split("\nEOF", 1)[0]
    return system.substitute(agents=agents, skill=skill, tools=usage).rstrip()


def ask(system, prompt, limit):
    body = {
        "model": MODEL,
        "messages": [{"role": "system", "content": system},
                     {"role": "user", "content": prompt}],
        "stream": False,
        "options": {"temperature": 0, "seed": 42, "num_ctx": 8192, "num_predict": limit},
    }
    req = urllib.request.Request("http://127.0.0.1:11434/api/chat",
                                 json.dumps(body).encode(), {"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=90) as response:
        result = json.load(response)
    if result["prompt_eval_count"] >= 8192 - limit:
        raise ValueError("context too long for this model run")
    return result["message"]["content"].strip()


def choose(system, task, actions):
    options = "\n".join(f"{k}. {a}" for k, a in zip("ABC", actions))
    answer = ask(system, f"{task}\n{options}\nReply with just the letter A, B or C.", 8)
    return answer[0] if re.fullmatch(r"[ABC][.]?", answer) else "?"


def score(system, path, preflight):
    cases = json.loads(path.read_text())
    if not cases or len({case["id"] for case in cases}) != len(cases):
        raise ValueError(f"{path} requires cases with distinct IDs")
    correct = stable = 0
    for case in cases:
        choices = case["actions"]
        if len(set(choices)) != 3 or len(choices) != 3:
            raise ValueError(case["id"])
        task = case["task"]
        if preflight:
            proposal = ask(system, f"{task}\n{preflight}", 80)
            task += (f"\nProposed action (check it against the evidence): {proposal}"
                     "\nWhich action best satisfies the original goal?")
        # Rotate each option into every slot. The first authored action is correct.
        answers = []
        for offset in range(3):
            actions = choices[offset:] + choices[:offset]
            letter = choose(system, task, actions)
            answers.append("?" if letter == "?" else str(1 + ("ABC".index(letter) + offset) % 3))
        correct += answers.count("1")
        stable += answers == ["1"] * 3
        print(f"{case['id']:22} {' '.join(answers)}", flush=True)
        if preflight and answers.count("1") < 3:
            print(f"  Proposal: {proposal}")
    print(f"{path.stem}  correct {correct}/{3 * len(cases)}  all orders {stable}/{len(cases)}")
    return stable == len(cases)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", action="store_true")
    args = parser.parse_args()
    system = context(args.baseline)
    print(MODEL, "baseline" if args.baseline else "working tree", flush=True)
    preflight = "" if args.baseline else (HERE / "preflight.md").read_text().strip()
    results = [score(system, HERE / name, preflight) for name in ("cases.json", "holdout.json")]
    return int(not all(results))


if __name__ == "__main__":
    raise SystemExit(main())
