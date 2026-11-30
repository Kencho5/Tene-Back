#!/usr/bin/env python3
import argparse
import html
import re
import subprocess
import sys
from pathlib import Path

KML_URL = "https://www.google.com/maps/d/kml?mid=1qdWMbRqQLJQZdnRm-b7KbqXHob5bNZg&forcekml=1"
DATA_DIR = Path(__file__).resolve().parent.parent / "data"


def mkhedruli(text):
    return "".join(
        chr(ord(c) - 0x1C90 + 0x10D0) if 0x1C90 <= ord(c) <= 0x1CBF else c for c in text
    )


def clean(text):
    return mkhedruli(" ".join(text.split()))


def non_empty(text):
    return clean(text.strip(" -\t\n")) or None


def content(raw):
    raw = raw.strip()
    if raw.startswith("<![CDATA[") and raw.endswith("]]>"):
        return raw[9:-3]
    return html.unescape(raw)


def split_name(name):
    if name.startswith("TENE - "):
        rest = name[7:]
        if rest.endswith(")") and "(" in rest:
            i = rest.rfind("(")
            return non_empty(rest[:i]) or rest, non_empty(rest[i + 1 : -1])
        return rest, None
    for match in re.finditer("TENE", name):
        if name[: match.start()].rstrip().endswith("-"):
            after = name[match.end() :].lstrip()
            for prefix in ("'Partner", "'PARTNER"):
                if after.startswith(prefix):
                    after = after[len(prefix) :]
            return non_empty(after) or name, non_empty(name[: match.start()])
    return name, None


def parse_description(desc):
    lines = [clean(re.sub("[⌚◾•]", "", line)) for line in desc.split("<br>")]
    hours = None
    assortment = None
    for i, line in enumerate(lines):
        if hours is None and line.startswith("სამუშაო საათები"):
            for nxt in lines[i + 1 :]:
                if not nxt:
                    break
                if non_empty(nxt):
                    hours = non_empty(nxt)
                    break
        if assortment is None and line.startswith("პროდუქციის ასორტიმენ"):
            assortment = ", ".join(l for l in lines[i + 1 :] if l) or None
    return hours, assortment


def parse_kml(kml):
    rows = []
    for block in re.findall(r"<Placemark>(.*?)</Placemark>", kml, re.S):
        name_match = re.search(r"<name>(.*?)</name>", block, re.S)
        coord_match = re.search(r"<coordinates>(.*?)</coordinates>", block, re.S)
        if not name_match or not coord_match:
            continue
        name = clean(content(name_match.group(1)))
        desc_match = re.search(r"<description>(.*?)</description>", block, re.S)
        desc = content(desc_match.group(1)) if desc_match else ""
        lng, lat = (float(x) for x in coord_match.group(1).strip().split(",")[:2])
        title, address = split_name(name)
        hours, assortment = parse_description(desc)
        rows.append((title, address, hours, assortment, lat, lng, name.lower()))
    return rows


def sql_literal(value):
    if value is None:
        return "NULL"
    if isinstance(value, float):
        return repr(value)
    return "'" + value.replace("'", "''") + "'"


def to_sql(rows):
    values = ",\n".join("(" + ", ".join(sql_literal(v) for v in row) + ")" for row in rows)
    return (
        "BEGIN;\n"
        "DELETE FROM store_locations;\n"
        "INSERT INTO store_locations "
        "(title, address, working_hours, assortment, latitude, longitude, search_text) VALUES\n"
        f"{values};\n"
        "COMMIT;\n"
    )


def main():
    parser = argparse.ArgumentParser(
        description="Download Tene store locations from Google My Maps and generate SQL."
    )
    parser.add_argument("--db-url", help="Apply the generated SQL to this database via psql")
    args = parser.parse_args()

    kml = subprocess.run(
        ["curl", "-fsSL", "--max-time", "60", KML_URL],
        check=True,
        capture_output=True,
    ).stdout.decode("utf-8")

    rows = parse_kml(kml)
    if not rows:
        sys.exit("No store locations found in KML, aborting")

    DATA_DIR.mkdir(exist_ok=True)
    (DATA_DIR / "store_locations.kml").write_text(kml, encoding="utf-8")
    sql_path = DATA_DIR / "store_locations.sql"
    sql_path.write_text(to_sql(rows), encoding="utf-8")
    print(f"{len(rows)} locations written to {sql_path}")

    if args.db_url:
        subprocess.run(
            ["psql", args.db_url, "-q", "-v", "ON_ERROR_STOP=1", "-f", str(sql_path)],
            check=True,
        )
        print("Applied to database")


if __name__ == "__main__":
    main()
