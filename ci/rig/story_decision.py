"""T-2017 predeclared selection. Supply arms.json and all judgement verdicts.json paths."""
import json
from pathlib import Path
import sys

from stories import IDS

MODELS = {"claude": "claude-opus-5-6", "codex": "gpt-6.3-astra"}


def comparison():
    for provider in MODELS:
        for arm in "ABC":
            for case in IDS[:-1]:
                count = 3 if arm != "A" and case == "story-request" else 1
                for number in range(1, count + 1):
                    yield provider, arm, case, number


def select(scores):
    """Return a candidate only with complete samples and no regression on it."""
    if set(comparison()) - scores.keys():
        return "incomplete"
    needs_line = any(sum(scores[p, "B", "story-request", i] for i in (1, 2, 3)) < 2
                     for p in MODELS)
    arm = "C" if needs_line else "B"
    for sample in comparison():
        if sample[1] == arm and not scores[sample]:
            if arm == "B" and sample[2] == "story-request":
                continue  # One miss does not justify the line.
            return "hold"
    return arm


def report(build, paths):
    arms = {v: k for k, v in json.loads(build.read_text())["arms"].items()}
    if set(arms.values()) != set("ABC"):
        raise ValueError("expected three distinct isolated builds")
    scores, fixtures, keys, settings = {}, {}, {}, {}
    for path in paths:
        path = path.resolve()
        run = json.loads(path.read_text())
        provider = run["provider"]
        arm = arms[run["binary_sha256"]]
        configuration = run["version"], run["permissions"]
        if (run["laid_only"] or not run["blind"] or run["requested_model"] != MODELS[provider]
                or run["effort"] != "high" or settings.setdefault(provider, configuration) != configuration):
            raise ValueError(f"wrong tier or mode at {path}")
        for result in run["cases"]:
            name = result["case"]
            if name not in IDS or "starter_sha256" in result:
                raise ValueError(f"unexpected fixture or playbook at {path}")
            print(path.parent.name, provider, arm, name, result["outcome"],
                  result.get("metrics", {}).get("total_tokens"))
            if result["outcome"] == "inconclusive":
                continue
            seed = json.loads((path.parent / name / "seed.json").read_text())
            sample = provider, arm, name, seed["sample"]
            # An oracle correction requires fresh samples of that case
            # across all arms. Unaffected cases retain their original runs.
            if (sample in scores or fixtures.setdefault(name, run["fixture_sha256"]) != run["fixture_sha256"]
                    or not result["models_confirmed"]
                    or not result["metrics"]["total_tokens"] or not result["cleanup"]
                    or keys.setdefault((name, seed["sample"]), seed["keys"]) != seed["keys"]):
                raise ValueError(f"duplicate or incomparable sample at {path}")
            scores[sample] = result["outcome"] == "passed"
    choice = select(scores)
    print("Comparison", choice)
    if choice in ("B", "C"):
        regressions = [scores.get((p, choice, "story-edit", 1)) for p in MODELS]
        if all(regressions):
            print("Selected", choice)
            return 0
        print("Regression", "hold" if False in regressions else "incomplete")
    return 1


if __name__ == "__main__":
    sys.exit(report(Path(sys.argv[1]), map(Path, sys.argv[2:])))
