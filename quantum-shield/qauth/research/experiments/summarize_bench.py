"""Summarize criterion output files (research_profiles) into JSON and a
markdown table: per profile, the criterion median estimate of each session,
the median across sessions and the min-max spread. Usage:
  python3 summarize_bench.py out.json run1.txt run2.txt ...
"""
import json
import re
import sys

UNIT = {"ns": 1e-3, "µs": 1.0, "us": 1.0, "ms": 1e3, "s": 1e6}
pat = re.compile(r"^(server_verify|client_build)/(\S+)\s*(?:\n\s*)?time:\s+\[\S+ \S+ (\S+) (\S+) \S+ \S+\]", re.M)
runs = []
for path in sys.argv[2:]:
    text = open(path).read()
    # criterion prints the name on its own line when it is long
    text = re.sub(r"\n\s+time:", " time:", text)
    found = {}
    for m in re.finditer(r"^(server_verify|client_build)/(\S+)\s+time:\s+\[(\S+) (\S+) (\S+) (\S+) (\S+) (\S+)\]", text, re.M):
        group, name = m.group(1), m.group(2)
        median = float(m.group(5)) * UNIT[m.group(6)]
        found[f"{group}/{name}"] = median
    load = open(path).readline().strip()
    runs.append({"file": path.split("/")[-1], "uptime": load, "median_us": found})
keys = list(runs[0]["median_us"])
table = {}
for k in keys:
    vals = sorted(r["median_us"][k] for r in runs if k in r["median_us"])
    table[k] = {"sessions_us": vals, "median_us": vals[len(vals) // 2], "min_us": vals[0], "max_us": vals[-1]}
json.dump({"runs": runs, "summary": table}, open(sys.argv[1], "w"), indent=1)
for group in ("server_verify", "client_build"):
    print(f"\n| {group} profile | median of sessions (µs) | range (µs) |\n|---|---|---|")
    for k in keys:
        if k.startswith(group):
            t = table[k]
            print(f"| {k.split('/')[1]} | {t['median_us']:.1f} | {t['min_us']:.1f}–{t['max_us']:.1f} |")
