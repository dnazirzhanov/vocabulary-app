#!/usr/bin/env python3
"""What shadowing has shown (docs/rust/cutover.md): reads the app's log on stdin.

    fly logs --app slovar-kg --no-tail | python3 server/tools/shadow_report.py
"""

import json
import statistics
import sys
from collections import Counter, defaultdict


def main() -> int:
    times: dict[str, list[list[float]]] = defaultdict(list)
    different: Counter[str] = Counter()
    where: dict[str, Counter[str]] = defaultdict(Counter)
    for line in sys.stdin:
        start = line.find("{")
        if start < 0 or '"shadow"' not in line:
            continue
        try:
            said = json.loads(line[start:])
        except ValueError:
            continue
        if said.get("message") != "shadow" or "path" not in said:
            continue
        times[said["path"]].append(said["ms"])
        if not said["same"]:
            different[said["path"]] += 1
            status = said["status"]
            places = said["where"] if status[0] == status[1] else [f"status {status[0]} -> {status[1]}"]
            where[said["path"]].update(places)
    total = sum(map(len, times.values()))
    if not total:
        print("No copies in this log. Is SHADOW_URL set?")
        return 1
    print(f"{total} copies, {sum(different.values())} different\n")
    print(f"{'copies':>7} {'differ':>6} {'python':>8} {'rust':>8}  ms, the middle one")
    for path, both in sorted(times.items(), key=lambda item: (-different[item[0]], -len(item[1]))):
        here, there = (statistics.median(ms[i] for ms in both) for i in (0, 1))
        print(f"{len(both):7} {different[path]:6} {here:8.1f} {there:8.1f}  {path}")
        for place, times_seen in where[path].most_common(5):
            print(f"{'':32}  {times_seen} at {place}")
    return 1 if different else 0


if __name__ == "__main__":
    sys.exit(main())
