"""Compare the actual profile tabs and visible site diagnostics of a US Core pair."""

import html
import json
import re
import xml.etree.ElementTree as ET
import zipfile
from collections import Counter
from pathlib import Path
from urllib.parse import unquote

from reference import require


def text(s):
    return " ".join(
        html.unescape(re.sub("<[^>]+>", " ", s)).replace("\u200b", "").split()
    )


def profiles(folder):
    result = {}
    for src in sorted((folder / "en").glob("StructureDefinition-*.json")):
        root = json.loads(src.read_bytes())["type"]
        body = re.sub(
            "<!--.*?-->", "", src.with_suffix(".html").read_text(), flags=re.DOTALL
        )
        for key, prefix in [("key", "k-"), ("diff", ""), ("snap", "s-")]:
            start = f'<div id="tabs-{key}">'
            if start not in body:
                continue
            panel = body.split(start, 1)[1].split('<div id="tabs-', 1)[0]
            layout = panel.split("<h4", 1)[0]
            fields = {}
            for m in re.finditer(r'<a name="([^"]+)"', layout):
                name = m[1]
                if not name.startswith(prefix + root):
                    continue
                row = layout[
                    layout.rfind("<tr", 0, m.start()) : layout.find("</tr>", m.end())
                ]
                cols = [
                    text(c) for c in re.findall("<td[^>]*>(.*?)</td>", row, re.DOTALL)
                ]
                card = (
                    re.search(r"\d+\.\.(?:\d+|\*)", cols[2].replace(" ", ""))
                    if len(cols) > 2
                    else None
                )
                require(name not in fields, f"Duplicate anchor {name} in {src}")
                fields[name] = (
                    card[0] if card else None,
                    len(cols) > 1 and "S" in cols[1].split(),
                )
            inv = {}
            panel = re.sub("<h4[^>]*>", "<h4>", panel)
            if "<h4>Constraints</h4>" in panel:
                table = panel.split("<h4>Constraints</h4>", 1)[1].split("</table>", 1)[
                    0
                ]
                for row in re.findall("<tr[^>]*>(.*?)</tr>", table, re.DOTALL):
                    cols = [
                        text(c)
                        for c in re.findall("<td[^>]*>(.*?)</td>", row, re.DOTALL)
                    ]
                    if len(cols) == 5 and cols[0] != "Id":
                        inv[cols[0]] = (cols[1], cols[-1])
            bindings = {}
            heading = re.search(
                r"<h4>Terminology Bindings(?: \(Differential\))?</h4>", panel
            )
            if heading:
                table = panel[heading.end() :].split("</table>", 1)[0]
                current = ""
                for row in re.findall("<tr[^>]*>(.*?)</tr>", table, re.DOTALL):
                    cols = re.findall("<td[^>]*>(.*?)</td>", row, re.DOTALL)
                    if len(cols) not in (6, 7) or text(cols[0]) == "Path":
                        continue
                    current = text(cols[0]) or current
                    value = re.search('data-clipboard-text="([^"]*)"', cols[3])
                    strength = text(cols[2])
                    name = current + ("/" + strength if not text(cols[0]) else "")
                    bindings[name] = (
                        strength,
                        html.unescape(value[1]) if value else None,
                    )
            result[src.stem + "/" + key] = (fields, inv, bindings)
    return result


def profile_comparison(java, native):
    a, b = profiles(java), profiles(native)
    require(a.keys() == b.keys(), "Profile tab inventory mismatch")
    summary = {}
    diffs = {}
    for k, (left, rules, terms) in a.items():
        right, other, bound = b[k]
        kind = k.split("/")[-1]
        c = summary.setdefault(kind, Counter())
        c["tabs"] += 1
        c["java_anchors"] += len(left)
        c["native_anchors"] += len(right)
        c["java_invariants"] += len(rules)
        c["native_invariants"] += len(other)
        c["java_bindings"] += len(terms)
        c["native_bindings"] += len(bound)
        changes = {
            "missing_bindings": sorted(terms.keys() - bound.keys()),
            "extra_bindings": sorted(bound.keys() - terms.keys()),
            "binding_strength_or_url": sorted(
                t for t in terms.keys() & bound.keys() if terms[t] != bound[t]
            ),
            "missing_anchors": sorted(left.keys() - right.keys()),
            "extra_anchors": sorted(right.keys() - left.keys()),
            "missing_invariants": sorted(rules.keys() - other.keys()),
            "extra_invariants": sorted(other.keys() - rules.keys()),
            "invariant_grade_or_expression": sorted(
                t for t in rules.keys() & other.keys() if rules[t] != other[t]
            ),
        }
        for i, attr in enumerate(["cardinality", "must_support"]):
            changes[attr] = sorted(
                t for t in left.keys() & right.keys() if left[t][i] != right[t][i]
            )
        for label, values in changes.items():
            c[label] += len(values)
            if values:
                diffs.setdefault(k, {})[label] = values
    return {"summary": summary, "differences": diffs}


def qa_compare(java, native):
    expected = Counter()
    actual = Counter()
    java_other, native_other = Counter(), Counter()
    section = None
    for line in (java / "qa.txt").read_text().splitlines():
        if line.startswith("== ") and line.endswith(" =="):
            section = line[3:-3]
        if not re.match("^(ERROR|WARNING|INFORMATION): ", line):
            continue
        level, msg = line.split(": ", 1)
        path = ""
        file = section
        if section == "n/a":
            origin = msg.split(": ", 1)[0].split("#", 1)[0].split("/output/")[-1]
            if origin.endswith((".html", ".details", ".md")):
                file = origin
                if "The link '" in msg:
                    path = msg.split("The link '", 1)[1].split("'", 1)[0]
                elif "does not contain the publish box" in msg:
                    path = "publish-box"
                elif "is not well formed" in msg:
                    path = "markup"
                elif "duplicate " in msg:
                    path = "duplicate"
                elif "contains the word" in msg:
                    path = "conformance"
                elif "This file starts" in msg:
                    path = "content-type"
        else:
            parts = msg.split(": ", 2)
            path = parts[1] if "/" in parts[0] else parts[0]
        key = (level.lower(), file, unquote(path))
        expected[key] += 1
        if not (level == "ERROR" and section == "n/a" and "The link '" in msg):
            java_other[key] += 1
    qa = json.loads((native / "qa.json").read_bytes())
    for issue in qa["issues"]:
        f, code, path = issue["file"], issue["code"], issue["path"]
        if f.endswith((".html", ".md", ".details")):
            path = {
                "missing-publish-box": "publish-box",
                "table-markup": "markup",
                "duplicate-anchor": "duplicate",
                "unmarked-conformance": "conformance",
                "html-content-type": "content-type",
                "html-in-markdown": "content-type",
            }.get(code, path)
        elif not f.endswith(".json"):
            f, path = "n/a", ""
        elif code == "missing-oid" and path == "identifier":
            path = "Resource"
        elif code == "FS1014" and path.startswith("Bundle.entry["):
            path = path.removesuffix(".fullUrl")
        key = (issue["severity"], f, unquote(path))
        actual[key] += 1
        if code not in ("broken-link", "canonical-target"):
            native_other[key] += 1
    result = {}
    for label, counts in [
        ("java", expected),
        ("native", actual),
        ("shared", expected & actual),
        ("java_only", expected - actual),
        ("native_only", actual - expected),
    ]:
        result[label] = Counter(k[0] for k in counts.elements())
        if label.endswith("_only"):
            result[label + "_locations"] = [[*k, n] for k, n in sorted(counts.items())]
    for name, site in (("java", java), ("native", native)):
        data = json.loads((site / "qa.json").read_bytes())
        require(
            result[name]
            == Counter(
                error=data["errs"] + data["broken-links"],
                warning=data["warnings"],
                information=data["hints"],
            ),
            f"Incomplete visible QA for {name}",
        )
        other = java_other if name == "java" else native_other
        require(
            sum(other.values()) == data["errs"] + data["warnings"] + data["hints"],
            f"Incorrect link classification for {name}",
        )
    result["non_link"] = {
        "shared": sum((java_other & native_other).values()),
        "java_only": sum((java_other - native_other).values()),
        "native_only": sum((native_other - java_other).values()),
    }
    return result


def expansions(site):
    bundle = json.loads((site / "expansions.json").read_bytes())
    result = {}
    for item in bundle["entry"]:
        v = item["resource"]
        codes = {(c.get("system"), c["code"]) for c in v["expansion"]["contains"]}
        require(result.setdefault(v["url"], codes) == codes, "Conflicting expansions")
    return result, len(bundle["entry"])


def compare(java, native):
    a, n = expansions(java)
    b, m = expansions(native)
    xml = ET.parse(native / "expansions.xml")
    require(len(xml.findall("{*}entry")) == m, "Expansion bundle size mismatch")
    xml_codes = {}
    for vs in xml.findall("{*}entry/{*}resource/{*}ValueSet"):
        url = vs.find("{*}url").attrib["value"]
        xml_codes[url] = {
            (c.find("{*}system").attrib["value"], c.find("{*}code").attrib["value"])
            for c in vs.findall("{*}expansion/{*}contains")
        }
    require(xml_codes == b, "Expansion XML differs from JSON")
    for fmt in ["xml", "json"]:
        name = f"expansions.{fmt}"
        with zipfile.ZipFile(native / (name + ".zip")) as z:
            require(
                z.read(name) == (native / name).read_bytes(), "Bad expansion download"
            )
    return {
        "tabs": profile_comparison(java, native),
        "qa": qa_compare(java, native),
        "expansions": {
            "java_entries": n,
            "native_entries": m,
            "java_urls": len(a),
            "native_urls": len(b),
            "java_codes": sum(map(len, a.values())),
            "native_codes": sum(map(len, b.values())),
            "differences": sorted(k for k in set(a) | set(b) if a.get(k) != b.get(k)),
        },
    }


if __name__ == "__main__":
    import sys

    print(
        json.dumps(
            compare(Path(sys.argv[1]) / "output", Path(sys.argv[2]) / "output"),
            indent=2,
        )
    )
