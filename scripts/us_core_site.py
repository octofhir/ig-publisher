"""Compare completed US Core sites. Count distinct local targets per source page."""

import argparse
import csv
import html
import json
import posixpath
import re
import xml.etree.ElementTree as ET
import zipfile
from collections import Counter
from pathlib import Path
from urllib.parse import unquote, urlsplit

from reference import require
from us_core_render import compare as compare_rendering
from us_core_compare import narratives
from us_core_semantics import compare as compare_semantics

LINK = re.compile(r"""\b(?:href|src)\s*=\s*["']([^"']+)["']""", re.IGNORECASE)
ANCHOR = re.compile(r"""\s(?:id|name)\s*=\s*["']([^"']+)["']""", re.IGNORECASE)
TITLE = re.compile(r"<title>(.*?)</title>", re.DOTALL | re.IGNORECASE)
TAG = re.compile(r"<[^>]+>")


def clean(body):
    return " ".join(html.unescape(TAG.sub(" ", body)).split())


def invariants(snapshot):
    return sorted(
        (element["id"], rule["key"], rule["severity"], rule.get("expression", ""))
        for element in snapshot["element"]
        for rule in element.get("constraint", [])
    )


def inspect(site,expected_artifacts=392):
    paths = {f.relative_to(site).as_posix() for f in site.rglob("*") if f.is_file()}
    pages = {
        f
        for f in paths
        if f.startswith("en/") and f.endswith(".html") and f.count("/") == 1
    }
    anchors = {}
    titles = {}
    headings = {}
    links = set()
    bad = []
    for page in sorted(pages):
        raw = (site / page).read_text()
        body = re.sub(
            r"<script\b([^>]*)>.*?</script>",
            r"<script \1></script>",
            re.sub(r"<!--.*?-->", "", raw, flags=re.DOTALL),
            flags=re.DOTALL,
        )
        if "{%" in body or "{{site." in body:
            bad.append(page)
        title = TITLE.search(body)
        titles[page] = clean(title[1]) if title else ""
        headings[page] = [
            clean(t)
            for t in re.findall(
                r"<h[2-6]\b[^>]*>(.*?)</h[2-6]>", body, re.DOTALL | re.IGNORECASE
            )
        ]
        # Rendered Markdown can display escaped examples of anchors as code.
        # Only consider attributes inside real HTML tags.
        tags = "\n".join(TAG.findall(body))
        anchors[page] = set(map(html.unescape, ANCHOR.findall(tags)))
        for href in LINK.findall(tags):
            href = html.unescape(href.strip())
            url = urlsplit(href)
            if url.scheme or url.netloc or href == "#":
                continue
            target = (
                posixpath.normpath(posixpath.join("en", unquote(url.path)))
                if url.path
                else page
            )
            links.add((page, target, unquote(url.fragment)))
    missing = {(p, t, a) for p, t, a in links if t not in paths}
    broken = {
        (p, t, a) for p, t, a in links if t in anchors and a and a not in anchors[t]
    }
    resources = {}
    suppressed_ids = []
    for f in sorted((site / "en").glob("*-*.json")):
        r = json.loads(f.read_bytes())
        if not isinstance(r, dict) or not r.get("resourceType"):
            continue
        if f.stem != r["resourceType"] + "-" + str(r.get("id")):
            require("id" not in r, f"Unexpected id {f}")
            suppressed_ids.append(f.name)
        x = ET.parse(f.with_suffix(".xml")).getroot()
        ns = "{http://hl7.org/fhir}"
        node = x.find(ns + "id")
        require(
            x.tag == ns + r["resourceType"]
            and (node.get("value") if node is not None else None) == r.get("id"),
            f"XML and JSON identities differ at {f}",
        )
        require(f.with_suffix(".ttl").stat().st_size > 0, f"No Turtle at {f}")
        resources[f.name] = r
    data = (site / "en/assets/js/artifacts-table-data.js").read_text().split("=", 1)[1]
    artifacts = json.loads(data.strip().rstrip(";"))["en"]["rows"]
    require(len(artifacts) == expected_artifacts, "Unexpected artifact count")
    require(
        all("en/" + row["u"] in pages for row in artifacts), "Artifact target missing"
    )
    expected_pages = {
        Path(f).stem + ".html"
        for f, r in resources.items()
        if r["resourceType"] != "ImplementationGuide"
    }
    require(
        {row["u"] for row in artifacts} == expected_pages, "Unexpected artifact targets"
    )
    counts = {
        "artifacts": len(artifacts),
        "html": len(pages),
        "redirects": sum(p[3:] in paths for p in pages),
        "resources": len(resources),
        "suppressed_ids": suppressed_ids,
        "local_links": len(links),
        "missing_files": len(missing),
        "broken_anchors": len(broken),
        "unresolved_liquid": bad,
    }
    return counts, titles, headings, links, missing, broken, resources


def compare(java, native):
    a, x, h, l, m, b, r = inspect(java)
    c, y, k, n, o, d, s = inspect(native)

    def diff(left, right):
        return sorted(t for t in left.keys() & right.keys() if left[t] != right[t])

    fields = Counter(
        key
        for f in r.keys() & s.keys()
        for key in r[f].keys() | s[f].keys()
        if r[f].get(key) != s[f].get(key)
    )
    def narrative_status(resources):
        status = {}
        for filename, resource in resources.items():
            narratives(resource, filename, status)
        return status

    left_status, right_status = map(narrative_status, (r, s))
    require(left_status == right_status, "Narrative locations or status differ")
    archives = {}
    for group in ("definitions", "examples"):
        for fmt in ("xml", "json", "ttl"):
            name = f"{group}.{fmt}.zip"
            with (
                zipfile.ZipFile(java / name) as left,
                zipfile.ZipFile(native / name) as right,
            ):
                archives[name] = {
                    "java": len(left.namelist()),
                    "native": len(right.namelist()),
                    "differences": sorted(set(left.namelist()) ^ set(right.namelist())),
                }
    profiles = 0
    elements = 0
    invariant_count = 0
    snapshot_changes = Counter()
    for f in native.glob("StructureDefinition-*.json"):
        sd = json.loads(f.read_bytes())
        expected = [e["id"] for e in sd["snapshot"]["element"]]
        java_elements = r[f.name]["snapshot"]["element"]
        rules = invariants(r[f.name]["snapshot"])
        require(rules == invariants(sd["snapshot"]), f"Snapshot invariant mismatch {f}")
        invariant_count += len(rules)
        require(
            [e["id"] for e in java_elements] == expected,
            f"Snapshot element mismatch {f}",
        )
        for left_element, right_element in zip(
            java_elements, sd["snapshot"]["element"], strict=True
        ):
            snapshot_changes.update(
                key
                for key in left_element.keys() | right_element.keys()
                if left_element.get(key) != right_element.get(key)
            )
        with f.with_suffix(".csv").open(newline="") as stream:
            require(
                [r["Id"] for r in csv.DictReader(stream)] == expected,
                f"CSV row mismatch {f}",
            )
        with zipfile.ZipFile(f.with_suffix(".xlsx")) as book:
            sheet = ET.fromstring(book.read("xl/worksheets/sheet1.xml"))
            require(
                len(sheet.findall(".//{*}row")) == len(expected) + 1,
                f"Worksheet row mismatch {f}",
            )
        ET.parse(f.with_suffix(".sch"))
        view = (native / "en" / (f.stem + "-definitions.html")).read_text()
        require(
            all(
                'name="' + html.escape(key, quote=False) + '"' in view
                for key in expected
            ),
            f"Missing definition anchor in {f}",
        )
        profiles += 1
        elements += len(expected)
    require(x == y and len(y) == 2365, "US Core page inventory or titles changed")
    require(a["redirects"] == c["redirects"] == 2365, "Root pages missing")
    require(not c["unresolved_liquid"], "Unrendered Liquid expressions")
    require(not o and not d, f"Broken links: {sorted(o | d)[:5]}")
    require(r.keys() == s.keys() and len(s) == 393, "Resource inventory changed")
    require(
        a["suppressed_ids"]
        == c["suppressed_ids"]
        == ["DocumentReference-discharge-summary.json"],
        "Unexpected id suppression",
    )
    require((profiles, elements) == (59, 3074), "Unexpected snapshot coverage")
    require(
        not any(entry["differences"] for entry in archives.values()),
        "Download inventory mismatch",
    )
    with zipfile.ZipFile(native / "full-ig.zip") as site:
        require(
            {
                "site/index.html",
                "site/en/index.html",
                "site/package.tgz",
                "site/qa.json",
            }
            <= set(site.namelist()),
            "Full site archive incomplete",
        )
    navigation = {}
    for page in (
        "index",
        "profiles-and-extensions",
        "examples",
        "terminology",
        "uscdi",
    ):

        def targets(links, source):
            return {
                target
                for p, target, _ in links
                if p == source and target in x and target != source
            }

        source = f"en/{page}.html"
        left, right = targets(l, source), targets(n, source)
        require(
            not (left - right), f"{page} missing targets: {sorted(left - right)[:5]}"
        )
        navigation[page] = {"java": len(left), "native": len(right)}
    rendering = compare_rendering(java, native)
    qa = rendering["qa"]
    # The Java QA log counts occurrences. The shared scan counts distinct targets.
    residual = Counter()
    audit_file = native / "link-audit.json"
    audit = json.loads(audit_file.read_bytes()) if audit_file.exists() else {}
    archived = {
        page: {unquote(url): (url, count) for url, count in links.items()}
        for page, links in audit.get("unchecked_releases", {}).items()
    }
    checked_pages = {}
    rewrites = audit.get("rewritten", {})
    for level, page, href, count in qa["java_only_locations"]:
        url = urlsplit(href)
        target = (
            posixpath.normpath(posixpath.join(posixpath.dirname(page), url.path))
            if url.path
            else page
        )
        link = (page, target, url.fragment)
        # Verify the actual output, including replacement page and fragment.
        replacement = rewrites.get(page, {}).get(href)
        if level == "error" and replacement:
            dst = urlsplit(replacement)
            relative = (page, "en/" + dst.path, dst.fragment)
            require(relative in n and relative not in o | d, f"Broken rewrite {relative}")
            residual["rewritten_to_verified_target"] += count
        elif level == "error" and href in archived.get(page, {}):
            raw, reported = archived[page][href]
            if page not in checked_pages:
                checked_pages[page] = Counter(map(html.unescape, LINK.findall((native / page).read_text())))
            require(reported == count == checked_pages[page][raw], f"Release link count changed {href}")
            residual["unchecked_releases"] += count
        elif level != "error" or link not in m | b:
            residual["unexplained"] += count
        elif link in n:
            residual["resolves_in_native"] += count
        else:
            residual["absent_from_native"] += count
    qa["java_only_link_check"] = residual
    return {
        "rendering": rendering,
        "semantics": compare_semantics(java, native),
        "navigation": navigation,
        "snapshot_field_changes": dict(sorted(snapshot_changes.items())),
        "profiles": profiles,
        "narrative_statuses": len(left_status),
        "invariants": invariant_count,
        "elements": elements,
        "archives": archives,
        "java": a,
        "native": c,
        "missing_pages": sorted(x.keys() - y.keys()),
        "extra_pages": sorted(y.keys() - x.keys()),
        "different_titles": diff(x, y),
        "different_headings": diff(h, k),
        "common_links": len(l & n),
        "java_only_links": len(l - n),
        "native_only_links": len(n - l),
        "native_only_missing_files": sorted(o - m),
        "native_only_broken_anchors": sorted(d - b),
        "native_missing_files": sorted(o),
        "native_broken_anchors": sorted(d),
        "java_missing_files": sorted(m),
        "java_broken_anchors": sorted(b),
        "different_resource_paths": sorted(r.keys() ^ s.keys()),
        "resource_field_changes": dict(sorted(fields.items())),
    }


def compare_pair(pair):
    return compare(pair / "java/output", pair / "native/output")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("pair", type=Path)
    args = cli.parse_args()
    result = compare_pair(args.pair)
    print(json.dumps(result, indent=2))
    rendered = result["rendering"]
    require(
        {k: v["tabs"] for k, v in rendered["tabs"]["summary"].items()}
        == {"key": 49, "diff": 59, "snap": 59},
        "Unexpected US Core tab coverage",
    )
    require(not rendered["tabs"]["differences"], "Profile semantics changed")
    require(not rendered["expansions"]["differences"], "Expansion codes differ")
    qa = rendered["qa"]
    require(
        not qa["non_link"]["java_only"] and not qa["non_link"]["native_only"],
        "Non-link diagnostics differ",
    )
    require(
        not qa["native_only"] and not qa["java_only_link_check"]["unexplained"],
        "Unexplained site diagnostics",
    )

    semantics = result["semantics"]
    for key in ["types", "choices", "slicing"]:
        require(
            not semantics[key]["differences"], f"Different {key} in rendered profiles"
        )
    for key in ["narratives", "xref", "valid_terminology"]:
        require(not semantics[key]["java_only"], f"Missing {key} links")
    require(
        not semantics["invalid_xhtml"]["native"],
        "Native narrative XHTML could not be parsed",
    )
    require(
        not semantics["unresolved"]["native"],
        "Native narrative contains an unresolved relative link",
    )
