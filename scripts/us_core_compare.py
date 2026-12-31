"""Check structure and report remaining differences for one US Core build pair."""

import json
import re
import tarfile
import xml.etree.ElementTree as ET
from collections import Counter
from pathlib import Path

from reference import require
from smart import element, rows


def constraints(e):
    result = element(e)
    result["contentReference"] = e.get("contentReference")
    result["invariants"] = sorted(
        (c["key"], c.get("severity", ""), c.get("expression", ""))
        for c in e.get("constraint", [])
    )
    return result


def diagnostics(projects, qa):
    keys = ("errs", "warnings", "hints", "suppressed-warnings", "suppressed-hints")
    reference = json.loads((projects[0] / "qa.json").read_bytes())
    counts = {key: qa[key] for key in keys}
    require(counts == {key: reference[key] for key in keys}, "Different QA totals")
    # The Java header also includes filtered messages. Read only visible sections.
    expected, actual = Counter(), Counter()
    file = None
    for line in (projects[0] / "qa.txt").read_text().splitlines():
        if line.startswith("== ") and line.endswith(" =="):
            file = line[3:-3]
        if not re.match(r"^(ERROR|WARNING|INFORMATION): ", line):
            continue
        level, rest = line.split(": ", 1)
        if file == "n/a":
            path = ""
        else:
            require(file and file.endswith(".json"), f"Missing section for {line}")
            parts = rest.split(": ", 2)
            path = parts[1] if "/" in parts[0] else parts[0]
        expected[file, level.lower(), path] += 1
    for issue in qa["issues"]:
        file, path = issue["file"], issue["path"]
        if not file.endswith(".json"):
            file, path = "n/a", ""
        elif issue["code"] == "missing-oid" and path == "identifier":
            path = "Resource"
        elif issue["code"] == "FS1014" and path.startswith("Bundle.entry["):
            path = path.removesuffix(".fullUrl")
        actual[file, issue["severity"], path] += 1
    require(
        actual == expected,
        f"QA locations differ, missing {(expected - actual).most_common(5)}, extra {(actual - expected).most_common(5)}",
    )
    require(
        sum(expected.values()) == sum(counts[k] for k in keys[:3]),
        "Incomplete QA sections",
    )
    return {**counts, "matched_visible_findings": sum(actual.values())}


def narratives(resource, key, output):
    text = resource.get("text", {})
    if "div" in text:
        div = ET.fromstring(text["div"])
        require(
            div.tag == "{http://www.w3.org/1999/xhtml}div", f"Invalid XHTML at {key}"
        )
        require("".join(div.itertext()).strip(), f"Empty narrative at {key}")
        output[key] = text["status"]
    if resource["resourceType"] == "Bundle":
        for i, entry in enumerate(resource.get("entry", [])):
            if "resource" in entry:
                narratives(entry["resource"], f"{key}#entry[{i}]", output)


def original_text(project):
    texts = {}
    for folder in ("input/resources", "input/examples", "fsh-generated/resources"):
        for path in (project / folder).glob("*.json"):
            resource = json.loads(path.read_bytes())
            key = resource["resourceType"], resource["id"]
            if resource.get("text", {}).get("div"):
                texts[key] = resource["text"]
    return texts


def compare(root):
    result = {}
    projects = [root / tool / "output" for tool in ("java", "native")]
    qa = json.loads((projects[1] / "qa.json").read_bytes())
    require(qa["checked"] == 393, "Not all US Core inputs were checked")
    result["qa"] = diagnostics(projects, qa)
    result["native_error_codes"] = dict(
        Counter(i["code"] for i in qa["issues"] if i["severity"] == "error")
    )
    with (
        tarfile.open(projects[0] / "package.tgz") as a,
        tarfile.open(projects[1] / "package.tgz") as b,
    ):

        def pair(name):
            return [json.load(t.extractfile("package/" + name)) for t in (a, b)]

        require(sorted(a.getnames()) == sorted(b.getnames()), "Different archive paths")
        result["members"] = len(a.getnames())
        x, y = pair("package.json")
        for manifest in (x, y):
            for k in ("date", "url"):
                manifest.pop(k, None)
            # Java appends a locale-dependent build timestamp.
            manifest["description"] = re.sub(
                r" \(built [^()]+\)$", "", manifest["description"]
            )
        require(x == y, "Manifest fields differ")
        x, y = pair(".index.json")
        require(x == y, "JSON indexes differ")
        require(rows(a) == rows(b), "ResourceList rows differ")
        result["indexed"] = len(x["files"])
        x, y = pair("other/spec.internals")
        require(x["paths"] == y["paths"], "Canonical path mismatch")
        require(sorted(x["targets"]) == sorted(y["targets"]), "Page targets differ")
        result["paths"] = len(x["paths"])
        result["targets"] = len(x["targets"])
        x, y = pair("other/validation-summary.json")
        require(x.keys() == y.keys(), "Validation scope differs")
        result["resources"] = len(x)
        for level in ("errors", "warnings"):
            result[level + "_by_resource"] = {
                k: {"java": x[k][level], "native": y[k][level]}
                for k in sorted(x)
                if x[k][level] != y[k][level]
            }
        result["error_verdict_mismatches"] = [
            k for k in sorted(x) if bool(x[k]["errors"]) != bool(y[k]["errors"])
        ]
        require(x == y, "Per-resource validation summaries differ")
        java_text, native_text = {}, {}
        authored = original_text(projects[1].parent)
        preserved = 0
        totals = Counter()
        conditions = []
        changed_fields = Counter()
        for name in sorted(a.getnames()):
            file = name.removeprefix("package/")
            if (
                not file.endswith(".json")
                or "/" in file.removeprefix("examples/")
                or "-" not in file
            ):
                continue
            x, y = pair(file)
            key = y["resourceType"], y["id"]
            if key in authored:
                require(
                    y.get("text") == authored[key], f"Replaced source text in {file}"
                )
                preserved += 1
            narratives(x, file, java_text)
            narratives(y, file, native_text)
            changed_fields.update(
                k for k in x.keys() | y.keys() if x.get(k) != y.get(k)
            )
            if x["resourceType"] != "StructureDefinition":
                continue
            require(
                x["differential"] == y["differential"], f"{file} differential mismatch"
            )
            totals["profiles"] += 1
            for u, v in zip(
                x["snapshot"]["element"], y["snapshot"]["element"], strict=True
            ):
                totals["elements"] += 1
                totals["invariants"] += len(u.get("constraint", []))
                left, right = constraints(u), constraints(v)
                diff = [
                    k for k in left.keys() | right.keys() if left.get(k) != right.get(k)
                ]
                require(left == right, f"{file} {u['id']} mismatch in {diff}")
                if u.get("condition") != v.get("condition"):
                    conditions.append(
                        {
                            "file": file,
                            "id": u["id"],
                            "java": u.get("condition"),
                            "native": v.get("condition"),
                        }
                    )
        require(java_text.keys() == native_text.keys(), "Different narrative coverage")
        top = sum("#" not in key for key in java_text)
        nested = len(java_text) - top
        require((top, nested) == (386, 5), "Unexpected narrative scope")
        result["narratives"] = {
            "top_level": top,
            "bundle_entries": nested,
            "status_differences": {
                key: {"java": status, "native": native_text[key]}
                for key, status in java_text.items()
                if status != native_text[key]
            },
        }
        if (projects[1].parent / "input").exists():
            require(preserved == len(authored) == 110, "Unexpected existing narratives")
            result["narratives"]["preserved_top_level"] = preserved
            result["narratives"]["generated_top_level"] = top - preserved
        result.update(totals)
        result["condition_differences"] = conditions
        for item in conditions:
            require(
                item
                == {
                    "file": "StructureDefinition-us-core-questionnaireresponse.json",
                    "id": "QuestionnaireResponse.questionnaire.extension:url",
                    "java": None,
                    "native": ["ele-1"],
                },
                f"New condition difference: {item}",
            )
        result["changed_resource_fields"] = dict(sorted(changed_fields.items()))
        require(
            (
                result["members"],
                result["indexed"],
                result["resources"],
                result["profiles"],
                result["elements"],
                result["invariants"],
            )
            == (399, 210, 393, 59, 3074, 3624),
            "Unexpected scope",
        )
    return result


if __name__ == "__main__":
    import argparse

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "pair", type=Path, help="Directory containing java/ and native/"
    )
    print(json.dumps(compare(parser.parse_args().pair), indent=2))
