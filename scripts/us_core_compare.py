"""Check structure and report remaining differences for one US Core build pair."""

import json
import re
import tarfile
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


def compare(root):
    result = {}
    projects = [root / tool / "output" for tool in ("java", "native")]
    qa = json.loads((projects[1] / "qa.json").read_bytes())
    require(qa["checked"] == 393, "Not all US Core inputs were checked")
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
        # Generation-disabled igpub validates a missing generated narrative
        # that Java fills in. Accept a future fix, fail on new error deltas.
        for key, counts in result["errors_by_resource"].items():
            require(
                key == "DiagnosticReport/cbc" and counts == {"java": 0, "native": 1},
                f"New error discrepancy for {key}: {counts}",
            )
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
