#!/usr/bin/env python3
"""Regenerate jq-cases.json: run every case in jq-inputs.json through the
reference jq and record its outputs, or that it failed.

Run from the repository root with the pinned jq on PATH:
    python3 src/query/testdata/regenerate.py
"""
import json
import subprocess
from pathlib import Path

PINNED = "jq-1.8.2"
HERE = Path(__file__).parent

version = subprocess.run(["jq", "--version"], capture_output=True, text=True).stdout.strip()
if version != PINNED:
    raise SystemExit(f"expected {PINNED}, found {version}")

spec = json.loads((HERE / "jq-inputs.json").read_text())
cases = []
for case in spec["cases"]:
    data = spec["inputs"][case["input"]]
    run = subprocess.run(
        ["jq", "-c", case["filter"]],
        input=json.dumps(data),
        capture_output=True,
        text=True,
    )
    entry = {"filter": case["filter"], "input": case["input"]}
    if run.returncode == 0:
        entry["outputs"] = [json.loads(line) for line in run.stdout.splitlines() if line]
    else:
        entry["error"] = True
    cases.append(entry)

out = {"jq": PINNED, "inputs": spec["inputs"], "cases": cases}
(HERE / "jq-cases.json").write_text(json.dumps(out, indent=1, ensure_ascii=False) + "\n")
print(f"wrote {len(cases)} cases")
