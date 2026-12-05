#!/usr/bin/env python3
"""Turn criterion's target/criterion/**/new/estimates.json into a markdown table.

Usage: bench-summary.py [CRITERION_DIR]   (default: target/criterion)
Prints markdown on stdout; the workflow appends it to the job summary.
"""
import json
import pathlib
import sys

root = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "target/criterion")


def fmt(ns):
    for unit, div in (("s", 1e9), ("ms", 1e6), ("us", 1e3)):
        if ns >= div:
            return f"{ns / div:.2f} {unit}"
    return f"{ns:.1f} ns"


rows = []
for est in sorted(root.glob("**/new/estimates.json")):
    name = "/".join(est.parent.parent.relative_to(root).parts)
    d = json.loads(est.read_text())
    mean = d["mean"]
    rows.append(
        (name, fmt(mean["point_estimate"]), fmt(mean["confidence_interval"]["lower_bound"]),
         fmt(mean["confidence_interval"]["upper_bound"]))
    )

print("### DISC benchmarks (criterion, mean time per iteration)")
print()
if not rows:
    print("No results found.")
else:
    print("| benchmark | mean | low | high |")
    print("|---|---|---|---|")
    for r in rows:
        print("| " + " | ".join(r) + " |")
