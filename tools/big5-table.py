#!/usr/bin/env python3
"""Regenerate src/big5.txt using Python's standard Big5 codec.

Each row is one lead byte. The columns are the 157 possible trail
bytes. A replacement character marks an unused or non-canonical pair.
This is a development tool. The Rust build needs only the table.
"""

from pathlib import Path


def character(lead, trail):
    pair = bytes([lead, trail])
    text = pair.decode("big5", errors="replace")
    if len(text) == 1 and text != "\ufffd" and text.encode("big5") == pair:
        return text
    return "\ufffd"


trails = [*range(0x40, 0x7F), *range(0xA1, 0xFF)]
rows = ("".join(character(lead, trail) for trail in trails) for lead in range(0xA1, 0xFA))
path = Path(__file__).resolve().parents[1] / "src" / "big5.txt"
path.write_text("".join(row + "\n" for row in rows), encoding="utf-8")
