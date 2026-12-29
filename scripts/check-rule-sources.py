#!/usr/bin/env python3
"""Check that the pages our order rules and charges come from still say so.

``rule_sources.json`` lists each page, what it is used for, the figures to look
for on it and the day a person last read it. A figure that is gone, or a page
nobody has read for 120 days, is a finding. A page that cannot be opened is
listed as not checked: that is about the network, not about our figures.

Exit code 1 means there is a finding, and ``--report`` writes the same text to a
file for the GitHub issue. A finding asks a person to read the page. It never
changes a rule or a charge.
"""

from __future__ import annotations

import argparse
import html
import json
import re
import sys
import urllib.request
from collections.abc import Callable
from dataclasses import dataclass, field
from datetime import date
from pathlib import Path
from typing import Any

SOURCES = Path(__file__).with_name("rule_sources.json")
MAX_AGE_DAYS = 120
_MAX_BYTES = 10_000_000


@dataclass
class Result:
    """What one run found."""

    findings: list[str] = field(default_factory=list)
    unread: list[str] = field(default_factory=list)


def _plain(page: str) -> str:
    """The page's text, with a space where each tag was."""
    return html.unescape(re.sub(r"<[^>]*>", " ", page))


def _has(text: str, figure: str) -> bool:
    """Whether ``figure`` stands on its own, not inside a longer number.

    A sign may stand apart from its number, as in ``0.03 %`` or ``₹ 20``.
    """
    wanted = re.escape(figure).replace("%", r"\s*%").replace("₹", r"₹\s*")
    before = r"(?<![\d.,])" if figure[0].isdigit() else ""
    after = r"(?![\d]|[.,]\d)" if figure[-1].isdigit() else ""
    return re.search(before + wanted + after, text) is not None


def check(sources: list[dict[str, Any]], fetch: Callable[[str], str], today: date) -> Result:
    """Look for each source's figures on its page."""
    result = Result()
    for source in sources:
        url, used_for = source["url"], source["used_for"]
        read_on = date.fromisoformat(source["read_on"])
        if (today - read_on).days > MAX_AGE_DAYS:
            result.findings.append(f"{used_for}: last read on {read_on.day} {read_on:%B %Y}. Read it again: {url}")
        if not source["figures"]:
            continue
        try:
            text = _plain(fetch(url))
        except (OSError, ValueError) as error:
            result.unread.append(f"{url} ({error})")
            continue
        gone = [figure for figure in source["figures"] if not _has(text, figure)]
        if gone:
            result.findings.append(f"{used_for}: no longer on the page: {', '.join(gone)}. Read it again: {url}")
    return result


def fetch_page(url: str) -> str:
    """Open one page."""
    request = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0 (compatible; FlintTrade)"})  # noqa: S310
    with urllib.request.urlopen(request, timeout=30) as response:  # noqa: S310
        return response.read(_MAX_BYTES).decode("utf-8", errors="replace")


def report(result: Result) -> str:
    """The run as Markdown."""
    lines = ["Some pages our order rules and charges come from need a person to read them again.", ""]
    lines += [f"- {finding}" for finding in result.findings] or ["- Nothing to read again."]
    if result.unread:
        lines += ["", "Not checked, because the page could not be opened:", ""]
        lines += [f"- {page}" for page in result.unread]
    lines += ["", "After reading a page, correct the figure if it changed and set `read_on` in `scripts/rule_sources.json`."]
    return "\n".join(lines) + "\n"


def main() -> int:
    """Run the check."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--report", type=Path, help="also write the report to this file")
    args = parser.parse_args()
    sources = json.loads(SOURCES.read_text(encoding="utf-8"))["sources"]
    result = check(sources, fetch_page, date.today())
    text = report(result)
    sys.stdout.write(text)
    if args.report:
        args.report.write_text(text, encoding="utf-8")
    return 1 if result.findings else 0


if __name__ == "__main__":
    raise SystemExit(main())
