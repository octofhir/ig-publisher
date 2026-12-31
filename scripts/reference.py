"""Rebuild the two synthetic IGs in isolation and compare patient verdicts (Python 3.12+)."""

import argparse
import hashlib
import json
import os
import shutil
import sqlite3
import subprocess
import tarfile
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SHA256 = "3d33d72c150fef1b2f9c9b1fcd81673621d96bd0a2f156425237419f5aaef0a8"
PACKAGES = (
    "fhir2.base.template#1.1.1",
    "hl7.fhir.pubpack#0.2.14",
    "hl7.fhir.r4.core#4.0.1",
    "hl7.fhir.r5.core#5.0.0",
    "hl7.fhir.uv.extensions.r4#5.4.1",
    "hl7.fhir.uv.tools.r4#1.3.1",
    "hl7.fhir.xver-extensions#0.1.0",
    "hl7.terminology.r4#7.6.0",
)


def require(condition, reason):
    if not condition:
        raise SystemExit(reason)


def fixture(home, name):
    project = home / name
    source = ROOT / "fixtures" / name
    project.mkdir(parents=True)
    shutil.copy(source / "ig.ini", project)
    shutil.copytree(source / "input", project / "input")
    return project


def publish(jar, home, name, expected, negative=False):
    project = fixture(home, name)
    if negative:
        reader = project / "input/examples/Patient-reader.json"
        patient = json.loads(reader.read_bytes())
        del patient["birthDate"]
        patient["identifier"][0]["system"] = (
            "https://example.org/fhir/clinic/id/regional"
        )
        reader.write_text(json.dumps(patient), encoding="utf-8")
    command = [
        "java",
        "-Xmx2g",
        f"-Duser.home={home}",
        "-jar",
        str(jar),
        "-ig",
        ".",
        "-generation-off",
        "-tx",
        "n/a",
        "-no-sushi",
        "-no-network",
    ]
    print(f"Running Java 3.0.12 on {name}", flush=True)
    result = subprocess.run(
        command,
        check=False,
        cwd=project,
        env={**os.environ, "HOME": str(home)},
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        timeout=420,
    )
    output = project / "output"
    qa_path = output / "qa.json"
    if (
        result.returncode
        or not qa_path.is_file()
        or not (output / "package.tgz").is_file()
    ):
        raise SystemExit(result.stdout[-3000:].decode(errors="replace"))
    qa = json.loads(qa_path.read_bytes())
    require(qa.get("errs") == sum(expected.values()), f"Unexpected Java QA: {qa}")
    print(
        f"Java QA: {qa['errs']} errors, {qa['warnings']} warnings, {qa['hints']} hints"
    )
    with tarfile.open(output / "package.tgz") as archive:
        with archive.extractfile("package/other/validation-summary.json") as src:
            summary = json.load(src)
        got = {
            k.split("/")[1]: v["errors"]
            for k, v in summary.items()
            if k.startswith("Patient/")
        }
        require(got == expected, f"Unexpected Java example verdicts: {got}")
        if negative:
            with archive.extractfile("package/other/validation-oo.json") as src:
                outcomes = json.load(src)
            issues = next(
                e["resource"]["issue"]
                for e in outcomes["entry"]
                if e["resource"]["id"] == "Patient-reader"
            )
            errors = [i for i in issues if i["severity"] == "error"]
            messages = [json.dumps(i) for i in errors]
            require(
                any("birthDate" in m for m in messages)
                and any("identifier" in m and "local" in m for m in messages),
                f"Expected inherited minimum and local slice errors: {messages}",
            )
            print(
                "Java enforced the inherited birthDate minimum and required local slice."
            )
        if name == "r4":
            dest = home / ".fhir/packages/example.clinic#0.1.0"
            require(not dest.exists(), "Expected a clean versioned cache")
            archive.extractall(dest, filter="data")
    return got


def check(binary, name, reference, extra=()):
    result = subprocess.run(
        [binary, "check", ROOT / "fixtures" / name, "--json", *extra],
        check=False,
        capture_output=True,
        text=True,
        timeout=60,
    )
    expected_code = 1 if any(reference.values()) else 0
    require(result.returncode == expected_code, result.stdout + result.stderr)
    report = json.loads(result.stdout)
    require(report["checked"] == len(reference), f"Unexpected example count: {report}")
    actual = dict.fromkeys(reference, 0)
    for issue in report["issues"]:
        if issue["severity"] == "error":
            patient = Path(issue["file"]).stem.removeprefix("Patient-")
            require(patient in actual, f"Unexpected error: {issue}")
            actual[patient] += 1
    require(
        actual == reference, f"Example error counts differ: {actual} vs {reference}"
    )
    print(f"igpub matches Java per-patient error counts: {actual}", flush=True)


def seed(home, cache):
    packages = home / ".fhir/packages"
    missing = [
        p for p in PACKAGES if not (cache / p / "package/package.json").is_file()
    ]
    require(not missing, f"Missing cached packages: {missing}")
    for package in PACKAGES:
        shutil.copytree(cache / package, packages / package)
    return packages


def compare(reference, native):
    fields = ("id", "path", "base", "min", "max", "sliceName", "fixedUri", "slicing")
    a, b = [json.loads((out / "qa.json").read_bytes()) for out in (reference, native)]
    for key in ("package-id", "ig-ver", "version", "errs", "broken-links"):
        require(a[key] == b[key], f"QA mismatch for {key}")
    with (
        tarfile.open(reference / "package.tgz") as a,
        tarfile.open(native / "package.tgz") as b,
    ):
        require(sorted(a.getnames()) == sorted(b.getnames()), "Archive members differ")

        def read(pair, name):
            with pair.extractfile("package/" + name) as src:
                return json.load(src)

        def rows(archive):
            with archive.extractfile("package/.index.db") as src:
                db = sqlite3.connect(":memory:")
                try:
                    db.deserialize(src.read())
                    return db.execute(
                        "SELECT * FROM ResourceList ORDER BY FileName"
                    ).fetchall()
                finally:
                    db.close()

        require(rows(a) == rows(b), "SQLite index rows differ")
        for name in [
            ".index.json",
            "other/validation-summary.json",
            "package.json",
            "other/spec.internals",
        ]:
            x, y = [read(t, name) for t in (a, b)]
            if name == "other/validation-summary.json":
                x, y = [{k: v["errors"] for k, v in obj.items()} for obj in (x, y)]
            elif name == "package.json":
                x, y = [
                    {
                        k: obj[k]
                        for k in (
                            "name",
                            "version",
                            "canonical",
                            "type",
                            "fhirVersions",
                            "dependencies",
                            "directories",
                        )
                    }
                    for obj in (x, y)
                ]
            elif name == "other/spec.internals":
                x, y = x["paths"], y["paths"]
            require(x == y, f"Contract mismatch for {name}")
        for name in ("dated-patient", "clinic-patient"):
            x, y = [
                read(t, f"StructureDefinition-{name}.json")["snapshot"]["element"]
                for t in (a, b)
            ]
            for left, right in zip(x, y, strict=True):
                for field in fields:
                    require(
                        left.get(field) == right.get(field),
                        f"{left['id']}: mismatch in {field}",
                    )
            print(f"{name}: matched {len(x)} snapshot rows")
        print(
            f"Matched {len(a.getnames())} archive paths, index, package metadata, canonical paths and resource errors."
        )


def interop(binary, jar, cache, home, expected):
    producer = fixture(home / "native", "r4")
    result = subprocess.run(
        [
            binary,
            "-ig",
            producer,
            "-generation-off",
            "-no-sushi",
            "-no-network",
            "-tx",
            "n/a",
            "-package-cache-folder",
            cache,
            "--json",
        ],
        capture_output=True,
        check=False,
        timeout=90,
    )
    require(result.returncode == 0, result.stdout + result.stderr)
    out = producer / "output"
    qa = json.loads((out / "qa.json").read_bytes())
    require(qa["errs"] == sum(expected.values()), "Unexpected producer errors")
    print(
        f"Native QA: {qa['errs']} errors, {qa['warnings']} warnings, {qa['hints']} hints"
    )
    compare(home / "r4/output", out)
    for negative in (False, True):
        isolated = home / ("negative" if negative else "positive")
        packages = seed(isolated, cache)
        require(
            not list(packages.glob("example.clinic#*")),
            "Expected a clean consumer cache",
        )
        dest = packages / "example.clinic#0.1.0"
        with tarfile.open(out / "package.tgz") as archive:
            archive.extractall(dest, filter="data")
        print(
            f"Java consumer with native package, negative control = {negative}",
            flush=True,
        )
        got = publish(
            jar, isolated, "consumer", {"reader": 2 if negative else 0}, negative
        )
        require(
            list(packages.glob("example.clinic#*")) == [dest],
            "Unexpected second copy of clinic package",
        )
        if not negative:
            check(binary, "consumer", got, ["--package-dir", dest / "package"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jar", required=True, type=Path)
    parser.add_argument("--cache", type=Path, default=Path.home() / ".fhir/packages")
    parser.add_argument("--igpub", type=Path, default=ROOT / "target/debug/igpub")
    parser.add_argument(
        "--interop",
        action="store_true",
        help="Build a native package and run Java consumers in fresh homes",
    )
    args = parser.parse_args()
    jar = args.jar.resolve(strict=True)
    binary = args.igpub.resolve(strict=True)
    with jar.open("rb") as src:
        require(
            hashlib.file_digest(src, "sha256").hexdigest() == SHA256,
            "Expected publisher.jar 3.0.12",
        )
    with tempfile.TemporaryDirectory(prefix="igpub-reference-") as tmp:
        home = Path(tmp).resolve()
        packages = seed(home, args.cache)
        primary = publish(
            jar,
            home,
            "r4",
            {"valid": 0, "both": 0, "missing-date": 1, "missing-local": 1},
        )
        check(binary, "r4", primary)
        if args.interop:
            interop(binary, jar, args.cache, home, primary)
            return
        package = packages / "example.clinic#0.1.0/package"
        # Require the versioned package extracted from the archive, not the auto-installed dev copy.
        dev = packages / "example.clinic#dev"
        if dev.exists():
            shutil.rmtree(dev)
        consumer = publish(jar, home, "consumer", {"reader": 0})
        check(binary, "consumer", consumer, ["--package-dir", package])


if __name__ == "__main__":
    main()
