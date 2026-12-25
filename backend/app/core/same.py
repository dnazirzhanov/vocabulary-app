"""Whether two servers gave the same answer (docs/rust/cutover.md). Nothing but Python is needed,
so the script that compares two local servers uses it too."""

from datetime import datetime, timedelta
from typing import Any

Difference = tuple[str, Any, Any]  # where, and what each one says


def moment(value: Any) -> datetime | None:
    try:
        return datetime.fromisoformat(value) if isinstance(value, str) and len(value) > 18 else None
    except ValueError:
        return None


def differences(
    one: Any, two: Any, apart: timedelta = timedelta(0), at: str = ""
) -> list[Difference]:
    """Where two answers differ. The same moment written two ways is the same; so are moments no
    further `apart` than this, for answers that hold the time they were asked at."""
    if isinstance(one, dict) and isinstance(two, dict):
        found = [
            (f"{at}.{key} (only in one)", None, None) for key in sorted(one.keys() ^ two.keys())
        ]
        for key in one.keys() & two.keys():
            found += differences(one[key], two[key], apart, f"{at}.{key}")
        return found
    if isinstance(one, list) and isinstance(two, list):
        if len(one) != len(two):
            return [(f"{at}[] length", len(one), len(two))]
        pairs = zip(one, two, strict=True)
        return [found for a, b in pairs for found in differences(a, b, apart, f"{at}[]")]
    if one == two and isinstance(one, bool) == isinstance(two, bool):
        return []
    first, second = moment(one), moment(two)
    if first and second and abs(first - second) <= apart:
        return []
    return [(at or ".", one, two)]
