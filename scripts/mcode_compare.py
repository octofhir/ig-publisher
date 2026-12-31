"""Compare a pair of full STU4 builds, preserving residual differences."""

import json
import sys
import tarfile
import zipfile
from collections import Counter
from pathlib import Path

from reference import require
from us_core_compare import narratives
from us_core_render import profile_comparison, qa_compare
from us_core_semantics import changes, delta, profile_types, xref
from us_core_semantics import narratives as narrative_links
from us_core_site import inspect, invariants


def package(out):
    members = {}
    names = set()
    status = {}
    with tarfile.open(out / "package.tgz") as t:
        for member in t:
            if member.isfile():
                names.add(member.name)
            if member.name.startswith(
                ("package/other/", "package/openapi/")
            ) or not member.name.endswith(".json"):
                continue
            v = json.load(t.extractfile(member))
            if not isinstance(v, dict) or not v.get("resourceType"):
                continue
            key = v["resourceType"] + "/" + v["id"]
            members[key] = member.name
            narratives(v, key, status)
    return members, status, names


def snapshot_differences(left, right):
    differences = []
    for a, b in zip(left["element"], right["element"], strict=True):
        for key in ("min", "max", "mustSupport", "isModifier", "isModifierReason", "isSummary",
                    "type", "slicing", "condition"):
            if a.get(key) != b.get(key):
                differences.append([a["id"], key, a.get(key), b.get(key)])
        for key in ("strength", "valueSet"):
            x, y = [e.get("binding", {}).get(key) for e in (a, b)]
            if x != y:
                differences.append([a["id"], "binding." + key, x, y])
    return differences


def compare(java, native):
    a, x, h, l, m, b, r = inspect(java, 349)
    c, y, k, n, o, d, s = inspect(native, 349)
    left, lj, lf = package(java)
    right, rj, rf = package(native)
    jlinks, jcodes, jbroken, jinvalid = narrative_links(java / "en")
    nlinks, ncodes, nbroken, ninvalid = narrative_links(native / "en")
    fields = Counter()
    snapshots = {}
    for f in sorted(r.keys() & s.keys()):
        fields.update(
            key for key in r[f].keys() | s[f].keys() if r[f].get(key) != s[f].get(key)
        )
        if r[f]["resourceType"] != "StructureDefinition":
            continue
        one, two = ([e["id"] for e in z[f]["snapshot"]["element"]] for z in [r, s])
        snapshots[f] = {
            "java": len(one),
            "native": len(two),
            "ordered": one == two,
            "element_differences": snapshot_differences(r[f]["snapshot"], s[f]["snapshot"]),
            "invariants": len(invariants(r[f]["snapshot"])),
            "same_invariants": invariants(r[f]["snapshot"]) == invariants(s[f]["snapshot"]),
            "missing": sorted(set(one) - set(two)),
            "extra": sorted(set(two) - set(one)),
        }
    jtypes = profile_types(java / "en")
    ntypes = profile_types(native / "en")
    archives = {}
    for group in ("definitions", "examples"):
        for fmt in ("xml", "json", "ttl"):
            name = f"{group}.{fmt}.zip"
            with zipfile.ZipFile(java / name) as z, zipfile.ZipFile(native / name) as w:
                archives[name] = delta(set(z.namelist()), set(w.namelist()))
    return {
        "java": a,
        "native": c,
        "pages": delta(set(x), set(y)),
        "different_titles": sorted(f for f in x.keys() & y.keys() if x[f] != y[f]),
        "different_headings": sorted(f for f in h.keys() & k.keys() if h[f] != k[f]),
        "links": {
            "shared": len(l & n),
            "java_only": len(l - n),
            "native_only": len(n - l),
            "native_missing": sorted(o),
            "native_fragments": sorted(d),
            "java_missing": sorted(m),
            "java_fragments": sorted(b),
        },
        "package_files": delta(lf, rf),
        "package": delta(set(left), set(right)),
        "package_paths": delta(set(left.values()), set(right.values())),
        "relative_links": delta(jlinks, nlinks),
        "terminology_links": delta(jcodes - jbroken, ncodes - nbroken),
        "invalid_narratives": {"java": jinvalid, "native": ninvalid},
        "broken_narratives": {"java": sorted(jbroken), "native": sorted(nbroken)},
        "narratives": delta(set(lj), set(rj)),
        "status_differences": sorted(
            f for f in lj.keys() & rj.keys() if lj[f] != rj[f]
        ),
        "resource_fields": dict(sorted(fields.items())),
        "snapshots": snapshots,
        "archives": archives,
        "types": changes(jtypes[0], ntypes[0]),
        "choices": changes(jtypes[1], ntypes[1]),
        "slicing": changes(jtypes[2], ntypes[2]),
        "xref": delta(xref(java / "en"), xref(native / "en")),
        "tabs": profile_comparison(java, native),
        "qa": qa_compare(java, native),
    }


if __name__ == "__main__":
    result = compare(*(Path(x) / "output" for x in sys.argv[1:]))
    print(json.dumps(result, indent=2))
    require(
        result["package"]["shared"] == 350 and len(result["snapshots"]) == 53,
        "Incomplete package",
    )
    require(
        all(x["ordered"] for x in result["snapshots"].values()),
        "Snapshot order or membership changed",
    )
    require(
        result["pages"]["shared"] == 2089 and not result["different_titles"],
        "Page inventory changed",
    )
    require(
        not result["native"]["missing_files"]
        and not result["native"]["broken_anchors"],
        "Broken local links",
    )
    require(not result["xref"]["java_only"], "Missing cross-references")
    require(
        all(x["same_invariants"] for x in result["snapshots"].values()),
        "Snapshot invariant key, severity, expression or multiplicity changed",
    )
    diagnostics = result["qa"]["non_link"]
    require(
        diagnostics["shared"] and not diagnostics["native_only"] and not diagnostics["java_only"],
        "Non-link diagnostics differ",
    )
    require(
        not any(x["element_differences"] for x in result["snapshots"].values()),
        "Snapshot fields differ",
    )
    for key in ("types", "choices", "slicing"):
        require(not result[key]["differences"], f"Rendered {key} differ")
    require(not result["tabs"]["differences"], "Profile semantics differ")
    require(
        not result["status_differences"]
        and not result["narratives"]["java_only"]
        and not result["narratives"]["native_only"],
        "Narrative coverage or status differs",
    )
    for key in ("relative_links", "terminology_links"):
        require(not result[key]["java_only"], f"Missing narrative {key}")
    require(not result["invalid_narratives"]["native"], "Malformed narrative")
    require(not result["broken_narratives"]["native"], "Unresolved narrative destination")
