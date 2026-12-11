#!/usr/bin/env python3
"""Generate the bounded Reeflat transition snapshot from one pinned wheel."""

import sys

if sys.version_info < (3, 11):
    raise SystemExit("Python 3.11 or newer is required")

import argparse
from bisect import bisect_right
from datetime import datetime, timezone
import hashlib
import io
import json
import os
from pathlib import Path
import struct
import tempfile
from urllib.request import urlopen
import zipfile
from zoneinfo import ZoneInfo


PACKAGE = "tzdata"
PACKAGE_VERSION = "2026.4"
IANA_VERSION = "2026d"
WHEEL_NAME = "tzdata-2026.4-py2.py3-none-any.whl"
WHEEL_SHA256 = "c2169a8b0a7a5e9674da5a135ccdfb2b3e671b333ed9fed17b41f73c34476e81"
FROM = 1577836800  # 2020-01-01T00:00:00Z, inclusive.
UNTIL = 2145916800  # 2038-01-01T00:00:00Z, exclusive.
OUTPUT = Path(__file__).resolve().parents[1] / "src/tzdb-2026d.json"
ZONE_PREFIX = "tzdata/zoneinfo/"


def wheel_bytes(path: Path | None) -> bytes:
    if path is not None:
        if path.name != WHEEL_NAME:
            raise ValueError(f"Expected wheel filename {WHEEL_NAME}")
        data = path.read_bytes()
    else:
        with urlopen(f"https://pypi.org/pypi/{PACKAGE}/{PACKAGE_VERSION}/json", timeout=30) as response:
            metadata = json.load(response)
        matches = [item for item in metadata["urls"] if item["filename"] == WHEEL_NAME]
        if len(matches) != 1:
            raise ValueError("Pinned wheel is absent or ambiguous in PyPI metadata")
        with urlopen(matches[0]["url"], timeout=60) as response:
            data = response.read()
    digest = hashlib.sha256(data).hexdigest()
    if digest != WHEEL_SHA256:
        raise ValueError(f"Wheel SHA-256 mismatch: {digest}")
    print(f"wheel SHA-256 valid: {digest}")
    return data


def tzif_block(data: bytes, start: int, width: int):
    if data[start:start + 4] != b"TZif":
        raise ValueError("Invalid TZif magic")
    counts = struct.unpack_from(">6I", data, start + 20)
    isut, isstd, leaps, times, types, chars = counts
    if types == 0:
        raise ValueError("TZif has no local time types")
    position = start + 44
    transition_times = struct.unpack_from(f">{times}{'q' if width == 8 else 'i'}", data, position)
    position += times * width
    indices = data[position:position + times]
    if len(indices) != times:
        raise ValueError("Truncated TZif transition indices")
    position += times
    offsets = []
    for _ in range(types):
        offset, _, _ = struct.unpack_from(">iBB", data, position)
        offsets.append(offset)
        position += 6
    position += chars + leaps * (width + 4) + isstd + isut
    if position > len(data) or any(index >= types for index in indices):
        raise ValueError("Malformed TZif block")
    return position, transition_times, indices, offsets


def explicit_transitions(data: bytes):
    version = data[4:5]
    if version not in (b"\x00", b"2", b"3", b"4"):
        raise ValueError(f"Unsupported TZif version {version!r}")
    end, times, indices, offsets = tzif_block(data, 0, 4)
    footer = b""
    if version != b"\x00":
        if data[end:end + 4] != b"TZif":
            raise ValueError("Missing TZif 64-bit block")
        end, times, indices, offsets = tzif_block(data, end, 8)
        footer = data[end:]
        if not (footer.startswith(b"\n") and footer.endswith(b"\n")):
            raise ValueError("Malformed TZif footer")
    if tuple(times) != tuple(sorted(set(times))):
        raise ValueError("TZif transitions are not strictly ordered")
    return version, [(at, offsets[index]) for at, index in zip(times, indices)], footer


def oracle_offset(zone: ZoneInfo, epoch: int) -> int:
    offset = datetime.fromtimestamp(epoch, timezone.utc).astimezone(zone).utcoffset()
    if offset is None:
        raise ValueError("ZoneInfo returned no UTC offset")
    seconds = offset.total_seconds()
    if seconds != int(seconds):
        raise ValueError("Subsecond UTC offset cannot be represented")
    return int(seconds)


def replay(rule: tuple[int, ...], transitions: tuple[int, ...], epoch: int) -> int:
    index = bisect_right(transitions, epoch)
    return rule[0] if index == 0 else rule[2 * index]


def expand_footer(zone: ZoneInfo, explicit: list[tuple[int, int]], footer: bytes,
                  values: list[int]) -> None:
    # ZoneInfo reads only the verified wheel bytes. Materialize its future rule
    # into exact UTC-second transitions; neither footer nor Python is shipped.
    if b"," not in footer or (explicit and explicit[-1][0] >= UNTIL):
        return
    previous = max(FROM, explicit[-1][0] if explicit else FROM)
    current = values[-1]
    while previous < UNTIL - 1:
        probe = min(previous + 3600, UNTIL - 1)
        observed = oracle_offset(zone, probe)
        if observed != current:
            low, high = previous + 1, probe
            while low < high:
                middle = (low + high) // 2
                if oracle_offset(zone, middle) == current:
                    low = middle + 1
                else:
                    high = middle
            changed = oracle_offset(zone, low)
            if changed == current:
                raise ValueError("Future-rule transition search did not advance")
            values.extend((low, changed))
            current = changed
        previous = probe


def validate_zone(zone_id: str, zone: ZoneInfo, rule: tuple[int, ...]):
    transitions = rule[1::2]
    probes = {FROM, UNTIL - 1}
    for transition in transitions:
        probes.update((transition - 1, transition, transition + 1))
    for epoch in probes:
        if FROM <= epoch < UNTIL and replay(rule, transitions, epoch) != oracle_offset(zone, epoch):
            raise ValueError(
                f"{zone_id}: transition offset mismatch at {epoch}; "
                f"snapshot={replay(rule, transitions, epoch)}, oracle={oracle_offset(zone, epoch)}, "
                f"last explicit transition={transitions[-1] if transitions else 'none'}"
            )
    for epoch in range(FROM, UNTIL, 6 * 3600):
        if replay(rule, transitions, epoch) != oracle_offset(zone, epoch):
            raise ValueError(
                f"{zone_id}: six-hour offset mismatch at {epoch}; "
                f"snapshot={replay(rule, transitions, epoch)}, oracle={oracle_offset(zone, epoch)}, "
                f"last explicit transition={transitions[-1] if transitions else 'none'}; "
                "future rule may be required"
            )


def collect(data: bytes):
    zone_index: dict[str, int] = {}
    rules: list[tuple[int, ...]] = []
    signatures: dict[tuple[int, ...], int] = {}
    v1_count = 0
    with zipfile.ZipFile(io.BytesIO(data)) as wheel:
        version_line = wheel.read(ZONE_PREFIX + "tzdata.zi").splitlines()[0]
        if version_line != f"# version {IANA_VERSION}".encode("ascii"):
            raise ValueError(f"Expected IANA {IANA_VERSION}, wheel declares {version_line!r}")
        zone_names = sorted(
            name for name in wheel.namelist()
            if name.startswith(ZONE_PREFIX) and wheel.read(name)[:4] == b"TZif"
        )
        for name in zone_names:
            zone_id = name[len(ZONE_PREFIX):]
            content = wheel.read(name)
            tzif_version, transitions, footer = explicit_transitions(content)
            v1_count += tzif_version == b"\x00"
            zone = ZoneInfo.from_file(io.BytesIO(content), key=zone_id)
            initial = oracle_offset(zone, FROM)
            values = [initial]
            current = initial
            for at, after in transitions:
                if FROM < at < UNTIL and after != current:
                    values.extend((at, after))
                    current = after
            expand_footer(zone, transitions, footer, values)
            rule = tuple(values)
            validate_zone(zone_id, zone, rule)
            if rule not in signatures:
                signatures[rule] = len(rules)
                rules.append(rule)
            zone_index[zone_id] = signatures[rule]
    if not zone_index:
        raise ValueError("No TZif zones found")
    return zone_index, rules, v1_count


def render(zone_index: dict[str, int], rules: list[tuple[int, ...]]) -> bytes:
    value = {
        "ianaVersion": IANA_VERSION,
        "packageVersion": PACKAGE_VERSION,
        "sourceSha256": WHEEL_SHA256,
        "supportedFromEpochSeconds": FROM,
        "supportedUntilEpochSeconds": UNTIL,
        "zoneIndex": zone_index,
        "rules": rules,
    }
    return (json.dumps(value, ensure_ascii=False, separators=(",", ":")) + "\n").encode("utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wheel", type=Path, help="Use a local pinned wheel without network access")
    parser.add_argument("--check", action="store_true", help="Compare without modifying the generated file")
    args = parser.parse_args()
    current = OUTPUT.read_bytes() if OUTPUT.is_file() else b""
    zone_index, rules, v1_count = collect(wheel_bytes(args.wheel))
    print(f"TZif zones: {len(zone_index)}; unique rule signatures: {len(rules)}; v1-only: {v1_count}")
    print("trusted UTC window: [2020-01-01T00:00:00Z, 2038-01-01T00:00:00Z)")
    print("all transition-boundary and six-hour offsets match pinned ZoneInfo")
    generated = render(zone_index, rules)
    if b"\r\n" in current:
        if b"\n" in current.replace(b"\r\n", b""):
            raise ValueError("Generated snapshot has mixed line endings")
        generated = generated.replace(b"\n", b"\r\n")
    if current.startswith(b"\xef\xbb\xbf"):
        generated = b"\xef\xbb\xbf" + generated
    if args.check:
        if not OUTPUT.is_file() or current != generated:
            raise ValueError("Generated snapshot differs from its pinned source")
        print(f"byte-for-byte check passed: {OUTPUT}")
        return
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    temp_name = None
    try:
        with tempfile.NamedTemporaryFile(dir=OUTPUT.parent, prefix=".task_iana_", suffix=".json", delete=False) as temp:
            temp.write(generated)
            temp_name = Path(temp.name)
        os.replace(temp_name, OUTPUT)
        temp_name = None
        print(f"generated output: {OUTPUT}")
    finally:
        if temp_name is not None:
            temp_name.unlink(missing_ok=True)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, struct.error, zipfile.BadZipFile) as error:
        raise SystemExit(f"TZDB generation failed: {error}") from error
