"""Build the pinned R4 SMART App Launch source with both publishers (Python 3.12+)."""

import argparse
import hashlib
import io
import json
import os
import shutil
import sqlite3
import subprocess
import tarfile
import time
import uuid
from pathlib import Path

from reference import PACKAGES, ROOT, SHA256, require

REVISION = "3aea9cc057629a437e1fefda433660aed60abc80"
SUPPORT = (
    *PACKAGES,
    "hl7.base.template#2.2.0",
    "hl7.fhir.template#2.2.0",
    "hl7.fhir.uv.extensions.r4#5.2.0",
    "hl7.fhir.uv.extensions.r4#5.3.0",
    "hl7.terminology.r4#7.1.0",
    "hl7.terminology.r4#7.3.0",
)
FLAGS = ["-ig", ".", "-generation-off", "-no-sushi", "-tx", "n/a", "-no-network"]


# These UUID-derived test OIDs are never used outside the disposable copy.
def repair(project):
    resources = project / "input/resources"
    for path in [
        *resources.glob("CodeSystem-*.json"),
        *resources.glob("ValueSet-*.json"),
    ]:
        r = json.loads(path.read_bytes())
        uid = uuid.uuid5(
            uuid.NAMESPACE_URL, "https://example.org/igpub-test/" + r["id"]
        )
        r["identifier"] = [
            {"system": "urn:ietf:rfc:3986", "value": f"urn:oid:2.25.{uid.int}"}
        ]
        path.write_text(json.dumps(r, indent=2), encoding="utf-8")
    path = resources / "Bundle-example1.json"
    r = json.loads(path.read_bytes())
    coding = r["entry"][0]["resource"]["type"][0]["coding"][0]
    require(coding["code"] == "laboratory", "Unexpected Bundle coding")
    coding["code"] = "prov"
    coding.pop("display", None)
    path.write_text(json.dumps(r, indent=2), encoding="utf-8")


def prepare(source, output, case):
    # Export tracked inputs from the pinned tree, excluding launchers and local modifications.
    archive = subprocess.check_output(
        [
            "git",
            "archive",
            "--format=tar",
            REVISION,
            "ig.ini",
            "input",
            "smart-template",
        ],
        cwd=source,
    )
    with tarfile.open(fileobj=io.BytesIO(archive)) as t:
        t.extractall(output, filter="data")
    template = output / "smart-template/package/package.json"
    text = template.read_text()
    require('"current"' in text, "SMART template dependency changed")
    template.write_text(text.replace('"current"', '"2.2.0"'))
    if case == "corrected":
        repair(output)
    if case == "negative":
        for stem in (
            "Task-task-for-ehr-launch",
            "Task-task-for-standalone-launch",
            "Basic-app-state",
        ):
            path = output / "input/resources" / (stem + ".json")
            r = json.loads(path.read_bytes())
            if stem.startswith("Basic"):
                r["code"]["coding"].append(
                    {"system": "https://myapp.example.org", "code": "extra"}
                )
            elif "standalone" in stem:
                item = r["input"][0]
                item["valueString"] = item.pop("valueUrl")
            else:
                r["input"].pop(0)
            path.write_text(json.dumps(r, indent=2), encoding="utf-8")


def java(jar, home, project):
    cmd = ["java", "-Xmx2500m", f"-Duser.home={home}", "-jar", str(jar), *FLAGS]
    log = project / "java.log"
    with (
        log.open("wb") as stream,
        subprocess.Popen(
            cmd,
            cwd=project,
            env={**os.environ, "HOME": str(home)},
            stdout=stream,
            stderr=subprocess.STDOUT,
        ) as proc,
    ):
        # Publisher 3.0.12 clears temp at startup but then writes the page tree
        # under _includes/en without creating that folder in generation-off mode.
        parent = project / "temp/pages/_includes"
        deadline = time.monotonic() + 600
        try:
            while proc.poll() is None:
                if time.monotonic() > deadline:
                    raise TimeoutError(log)
                if parent.is_dir():
                    try:
                        (parent / "en").mkdir(exist_ok=True)
                    except FileNotFoundError:
                        pass
                time.sleep(0.15)
        finally:
            if proc.poll() is None:
                proc.kill()
        require(proc.returncode == 0, f"Java build failed, see {log}")
    require((project / "output/package.tgz").is_file(), f"No Java package, see {log}")


def rows(archive):
    db = sqlite3.connect(":memory:")
    try:
        db.deserialize(archive.extractfile("package/.index.db").read())
        return db.execute("SELECT * FROM ResourceList ORDER BY FileName").fetchall()
    finally:
        db.close()


def element(e):
    # Compare effective constraints. Java also emits tooling extensions on
    # primitive values and different descriptive text.
    fields = (
        "id",
        "path",
        "sliceName",
        "base",
        "slicing",
        "min",
        "max",
        "mustSupport",
        "isModifier",
    )
    result = {
        k: v for k, v in e.items() if k in fields or k.startswith(("pattern", "fixed"))
    }
    result["type"] = [
        {
            k: v
            for k, v in t.items()
            if k in ("code", "profile", "targetProfile", "aggregation", "versioning")
        }
        for t in e.get("type", [])
    ]
    result["binding"] = (
        {k: e["binding"].get(k) for k in ("strength", "valueSet")}
        if "binding" in e
        else None
    )
    return result


def compare(reference, native, case):
    result = {}
    counts = []
    for name, project in (("java", reference), ("native", native)):
        qa = json.loads((project / "output/qa.json").read_bytes())
        require(
            qa["errs"] == {"original": 5, "negative": 8, "corrected": 0}[case],
            f"{name} unexpected QA: {qa}",
        )
        counts.append(
            {
                k: qa[k]
                for k in (
                    "errs",
                    "warnings",
                    "hints",
                    "suppressed-warnings",
                    "suppressed-hints",
                )
            }
        )
        result[name] = counts[-1]
    for field in ("warnings", "suppressed-warnings", "suppressed-hints"):
        require(
            counts[0][field] == counts[1][field], f"QA mismatch in {field}: {counts}"
        )
    with (
        tarfile.open(reference / "output/package.tgz") as a,
        tarfile.open(native / "output/package.tgz") as b,
    ):
        require(sorted(a.getnames()) == sorted(b.getnames()), "archive paths differ")
        result["members"] = len(a.getnames())

        def pair(name):
            return [json.load(t.extractfile("package/" + name)) for t in (a, b)]

        x, y = pair("package.json")
        for field in (x.keys() | y.keys()) - {"date", "url"}:
            require(x.get(field) == y.get(field), f"manifest mismatch {field}")
        x, y = pair(".index.json")
        require(x == y, "JSON indexes differ")
        require(rows(a) == rows(b), "SQLite indexes differ")
        result["indexed"] = len(x["files"])
        x, y = pair("other/spec.internals")
        require(x["paths"] == y["paths"], "canonical paths differ")
        require(set(x["targets"]) == set(y["targets"]), "page targets differ")
        result["targets"] = len(x["targets"])
        result["paths"] = len(x["paths"])
        x, y = pair("other/validation-summary.json")
        require(x == y, "per-resource errors or warnings differ")
        result["resources"] = len(x)
        result["resource_errors"] = {
            k: r["errors"] for k, r in x.items() if r["errors"]
        }
        expected = {} if case == "corrected" else {"Bundle/example1": 1}
        if case == "negative":
            expected.update(
                {
                    "Basic/app-state": 1,
                    "Task/task-for-ehr-launch": 1,
                    "Task/task-for-standalone-launch": 1,
                }
            )
        require(result["resource_errors"] == expected, "Unexpected resource verdicts")
        result["snapshot_rows"] = {}
        for name in a.getnames():
            if not name.startswith("package/StructureDefinition-"):
                continue
            x, y = pair(name.removeprefix("package/"))
            left, right = [r["snapshot"]["element"] for r in (x, y)]
            for u, v in zip(left, right, strict=True):
                require(
                    element(u) == element(v),
                    f"{name}: constraint mismatch at {u['id']}",
                )
            result["snapshot_rows"][x["id"]] = len(left)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--cache", type=Path, default=Path.home() / ".fhir/packages")
    parser.add_argument("--jar", type=Path, required=True)
    parser.add_argument("--igpub", type=Path, default=ROOT / "target/debug/igpub")
    parser.add_argument(
        "--work",
        type=Path,
        required=True,
        help="New directory for isolated caches, projects and comparison.json",
    )
    args = parser.parse_args()
    jar = args.jar.resolve(strict=True)
    binary = args.igpub.resolve(strict=True)
    with jar.open("rb") as src:
        require(
            hashlib.file_digest(src, "sha256").hexdigest() == SHA256,
            "Expected Java Publisher 3.0.12",
        )
    root = args.work.resolve()
    root.mkdir()
    report = {
        "source": REVISION,
        "publisher": "3.0.12",
        "jar_sha256": SHA256,
        "flags": FLAGS,
        "packages": SUPPORT,
    }
    for case in ("original", "negative", "corrected"):
        print("Building", case, flush=True)
        home = root / case
        cache = home / ".fhir/packages"
        for name in SUPPORT:
            shutil.copytree(args.cache / name, cache / name)
        ref = home / "java"
        native = home / "native"
        prepare(args.source, ref, case)
        shutil.copytree(ref, native)
        java(jar, home, ref)
        with (native / "build.log").open("wb") as log:
            subprocess.run(
                [binary, *FLAGS, "-package-cache-folder", cache, "--json"],
                cwd=native,
                stdout=log,
                stderr=subprocess.STDOUT,
                timeout=120,
                check=True,
            )
        report[case] = compare(ref, native, case)
        print(json.dumps(report[case], indent=2), flush=True)
        (root / "comparison.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
