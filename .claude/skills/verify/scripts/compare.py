#!/usr/bin/env python3
"""Asks two servers the same questions on the same database and shows every answer that differs,
with the time and the database's CPU each took. Local servers with AUTH_MODE=dev only.

    compare.py --database vocab_copy http://localhost:8301 http://localhost:8302 --learners 200

The first server is the one taken as right. Nothing learners wrote is printed: only where in an
answer the difference is, unless --values is given.
"""

import argparse
import json
import statistics
import subprocess
import time
import urllib.error
import urllib.request
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from datetime import UTC, datetime
from typing import Any

SCREENS = """/api/me /api/me/wording-reports /api/decks /api/decks/mine /api/decks/library /api/progress
/api/progress/decks /api/sessions/active /api/groups /api/tasks /api/readings /api/reading-assignments
/api/reading-answers/counts /api/card-reports /api/me/pace?deck_id=a1-a2 /api/decks/a1-a2/stats
/api/decks/a1-a2/words /api/sync/decks /api/study/pack?device_id=0f8fad5b-d9cb-469f-a165-70867728950e
/api/push/key /api/shadowing/exercises /api/speaking/questions /api/speaking/sessions /api/writing/topics
/api/writing/questions /api/writing/submissions /api/mentor/coach /api/mentor/memory /api/mentor/goal
/api/mentor/schedule /api/mentor/conversations /api/mentor/history""".split()
GROUP = "/api/groups/{id}/board /api/groups/{id}/board?period=week /api/groups/{id}/tests".split()
DECK = "/api/decks/{id}/words /api/decks/{id}/stats /api/decks/{id}/edit /api/me/pace?deck_id={id}".split()


def ask(base: str, path: str, subject: str, now: str) -> tuple[int, Any, float]:
    headers = {"X-Dev-User": subject.removeprefix("dev|"), "X-Dev-Now": now}
    headers["X-Time-Zone"] = "Asia/Bishkek"
    started = time.perf_counter()
    try:
        with urllib.request.urlopen(urllib.request.Request(base + path, headers=headers)) as answer:
            status, body = answer.status, answer.read()
    except urllib.error.HTTPError as error:
        status, body = error.code, error.read()
    took = time.perf_counter() - started
    try:
        return status, json.loads(body), took
    except ValueError:
        return status, body.decode(errors="replace"), took


def moment(value: str) -> datetime | None:
    try:
        return datetime.fromisoformat(value) if len(value) > 18 else None
    except ValueError:
        return None


def differences(one: Any, two: Any, at: str = "") -> list[tuple[str, Any, Any]]:
    """Where two answers differ. The same moment written two ways is the same."""
    if isinstance(one, dict) and isinstance(two, dict):
        missing = object()
        found = []
        for key in sorted(one.keys() | two.keys()):
            a, b = one.get(key, missing), two.get(key, missing)
            if a is missing or b is missing:
                found.append((f"{at}.{key} (only in one)", None, None))
            else:
                found += differences(a, b, f"{at}.{key}")
        return found
    if isinstance(one, list) and isinstance(two, list):
        if len(one) != len(two):
            return [(f"{at}[] length", len(one), len(two))]
        return [d for a, b in zip(one, two, strict=True) for d in differences(a, b, f"{at}[]")]
    if one == two and type(one) is type(two):
        return []
    if isinstance(one, str) and isinstance(two, str):
        a, b = moment(one), moment(two)
        if a and b and a == b:
            return []
    if isinstance(one, int | float) and isinstance(two, int | float) and one == two:
        return []
    return [(at or ".", one, two)]


def database_cpu(name: str) -> float:
    listed = subprocess.run(["ps", "-axo", "cputime=,command="], capture_output=True, text=True, check=True)
    total = 0.0
    for line in listed.stdout.splitlines():
        if "postgres:" in line and f" {name} " in line:
            minutes, seconds = line.split()[0].split(":")
            total += int(minutes) * 60 + float(seconds)
    return total


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("servers", nargs=2)
    parser.add_argument("--database", required=True)
    parser.add_argument("--learners", type=int, default=100)
    parser.add_argument("--now", default=datetime.now(UTC).isoformat())
    parser.add_argument("--only", default="", help="paths holding this text")
    parser.add_argument("--values", action="store_true", help="show what differs, not only where")
    args = parser.parse_args()

    def rows(sql: str) -> list[str]:
        found = subprocess.run(["psql", "-At", args.database, "-c", sql], capture_output=True, text=True, check=True)
        return found.stdout.split("\n")[:-1]

    learners = rows(f"SELECT auth_subject FROM users WHERE auth_subject LIKE 'dev|%' ORDER BY md5(id::text) LIMIT {args.learners}")
    # By screen: each path, and who asks.
    asked: dict[str, list[tuple[str, str]]] = defaultdict(list)
    for who in learners:
        for screen in SCREENS:
            asked[screen].append((screen, who))
    named = "(SELECT id FROM users WHERE auth_subject = '{}')"
    for who in learners[: max(10, args.learners // 5)]:
        me = named.format(who)
        for group in rows(f"SELECT group_id FROM group_members WHERE user_id = {me}"):
            for screen in GROUP:
                asked[screen].append((screen.format(id=group), who))
        given = f"SELECT deck_id FROM deck_assignments a JOIN group_members m USING (group_id) WHERE user_id = {me}"
        for deck in rows(f"SELECT id FROM decks WHERE owner_id = {me} UNION {given} LIMIT 4"):
            for screen in DECK:
                asked[screen].append((screen.format(id=deck), who))

    differ = 0
    print(f"{'':52} {'asked':>6} {'differ':>6}   {'ms, median':>12}   {'database ms':>12}")
    for screen, questions in sorted(asked.items()):
        if args.only not in screen:
            continue
        told: list[list[Any]] = []
        cost = []
        for server in args.servers:
            before = database_cpu(args.database)
            with ThreadPoolExecutor(4) as pool:
                told.append(list(pool.map(lambda q, server=server: ask(server, *q, args.now), questions)))
            spent = (database_cpu(args.database) - before) * 1000 / len(questions)
            cost.append((statistics.median(t for _, _, t in told[-1]) * 1000, spent))
        where: dict[str, int] = defaultdict(int)
        bad = 0
        for (path, who), one, two in zip(questions, *told, strict=True):
            found = differences({"status": one[0], "body": one[1]}, {"status": two[0], "body": two[1]})
            bad += bool(found)
            for at, a, b in found:
                where[f"{at}: {a!r} / {b!r} ({who} {path})" if args.values else at] += 1
        differ += bad
        (t1, d1), (t2, d2) = cost
        print(f"{screen[:52]:52} {len(questions):6} {bad:6}   {t1:5.1f} {t2:6.1f}   {d1:5.1f} {d2:6.1f}")
        for at, times in list(where.items())[:6]:
            print(f"      {times} x {at}")
    print(f"{differ} answers differ")
    return 1 if differ else 0


if __name__ == "__main__":
    raise SystemExit(main())
