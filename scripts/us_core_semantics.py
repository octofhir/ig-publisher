"""Inspect semantic links on both sides of a completed US Core site run."""

import html
import json
import re
import xml.etree.ElementTree as ET
from functools import cache
from pathlib import Path
from urllib.parse import urlsplit

from reference import require
from us_core_render import text


def hrefs(s):
    return [html.unescape(x) for x in re.findall(r'<a\b[^>]*\bhref="([^"]*)"', s)]


def xref(site):
    result = set()
    for typ, heading in [
        ("StructureDefinition", "<b>Usages:</b>"),
        ("ValueSet", "<b>References</b>"),
        ("CodeSystem", "referenced in the definition of the following value sets:"),
    ]:
        for f in site.glob(typ + "-*.json"):
            body = f.with_suffix(".html").read_text()
            m = re.search(heading + r"\s*</p>\s*<ul>(.*?)</ul>", body, re.DOTALL)
            if not m:
                continue
            for item in re.findall("<li>(.*?)</li>", m[1], re.DOTALL):
                kind = item.split("<", 1)[0].strip().rstrip(":")
                for link in hrefs(item):
                    result.add((f.stem, kind, link))
    return result


SLICE = re.compile(
    r"Slice: (Unordered|Ordered), (\w+) by ([\w:$\.\[\]]+(?:, [\w:$\.\[\]]+)*)"
)


def profile_types(site):
    types = {}
    slices = {}
    choices = {}
    for f in site.glob("StructureDefinition-*.json"):
        root = json.loads(f.read_bytes())["type"]
        body = re.sub(
            "<!--.*?-->", "", f.with_suffix(".html").read_text(), flags=re.DOTALL
        )
        for tab, prefix in [("key", "k-"), ("diff", ""), ("snap", "s-")]:
            start = f'<div id="tabs-{tab}">'
            if start not in body:
                continue
            layout = (
                body.split(start, 1)[1].split('<div id="tabs-', 1)[0].split("<h4", 1)[0]
            )
            key = None
            for row in re.findall(r"<tr\b[^>]*>(.*?)</tr>", layout, re.DOTALL):
                c = re.findall(r"<td\b[^>]*>(.*?)</td>", row, re.DOTALL)
                if len(c) < 5:
                    continue
                name = re.search(r'<a name="([^"]+)"', c[0])
                targets = hrefs(c[3])
                if name and name[1].startswith(prefix + root):
                    key = (f.stem, tab, name[1])
                    types[key] = targets
                    if m := SLICE.search(text(c[4])):
                        slices[key] = m.groups()
                elif (
                    key and not name and "_x_" in key[2] and not text(c[2]) and targets
                ):
                    label = text(c[0]).split(".")[-1].strip()
                    choices[(*key, label)] = targets
    return types, choices, slices


def changes(left, right):
    diff = [
        [*k, left.get(k), right.get(k)]
        for k in sorted(left.keys() | right.keys())
        if left.get(k) != right.get(k)
    ]
    return {"java": len(left), "native": len(right), "differences": diff}


def narratives(site):
    @cache
    def anchors(page):
        body = (site / page).read_text()
        return set(re.findall(r'\b(?:name|id)=["\x27]([^"\x27]+)', body))

    result = set()
    codes = set()
    dangling = set()
    invalid = []
    for f in site.glob("*-*.json"):
        v = json.loads(f.read_bytes())
        if not isinstance(v, dict) or not v.get("resourceType"):
            continue
        div = v.get("text", {}).get("div", "")
        if not div:
            continue
        try:
            ET.fromstring(div)
        except ET.ParseError:
            invalid.append(f.stem)
        for href in hrefs(div):
            u = urlsplit(href)
            if not u.scheme and not u.netloc and u.path.endswith(".html"):
                if (
                    Path(u.path).name != u.path
                    or not (site / u.path).is_file()
                    or (u.fragment and u.fragment not in anchors(u.path))
                ):
                    dangling.add((f.stem, href))
                else:
                    result.add((f.stem, href))
            if u.hostname in {
                "loinc.org",
                "snomed.info",
                "www.snomed.org",
                "vsac.nlm.nih.gov",
                "terminology.hl7.org",
            } or u.path.startswith(("ValueSet-", "CodeSystem-")):
                if u.hostname == "loinc.org":
                    href = "https://loinc.org/" + u.path.strip("/")
                codes.add((f.stem, href))
    return result, codes, dangling, invalid


def delta(a, b):
    return {
        "java": len(a),
        "native": len(b),
        "shared": len(a & b),
        "java_only": sorted(a - b),
        "native_only": sorted(b - a),
    }


def compare(java, native):
    j, n = java / "en", native / "en"
    a, c, d, invalid = narratives(j)
    b, e, f, bad = narratives(n)
    typ, choices, slices = profile_types(j)
    other, opts, disc = profile_types(n)
    require(
        (len(typ), len(choices), len(slices)) == (4509, 1326, 241),
        "Missing type or slicing tables",
    )
    inbound = xref(j)
    require(len(inbound) == 513, "Unexpected US Core usage table coverage")
    return {
        "types": changes(typ, other),
        "choices": changes(choices, opts),
        "slicing": changes(slices, disc),
        "xref": delta(inbound, xref(n)),
        "valid_terminology": delta(c - d, e - f),
        "narratives": delta(a, b),
        "terminology": delta(c, e),
        "unresolved": delta(d, f),
        "invalid_xhtml": {"java": invalid, "native": bad},
    }


if __name__ == "__main__":
    import sys

    print(json.dumps(compare(*(Path(x) / "output" for x in sys.argv[1:])), indent=2))
