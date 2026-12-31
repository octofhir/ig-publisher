"""Rebuild the two synthetic IGs in isolation and compare patient verdicts (Python 3.12+)."""

import argparse
import hashlib
import json
import os
import shutil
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


def publish(jar, home, name, expected):
    project = home / name
    source = ROOT / "fixtures" / name
    project.mkdir()
    shutil.copy(source / "ig.ini", project)
    shutil.copytree(source / "input", project / "input")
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jar", required=True, type=Path)
    parser.add_argument("--cache", type=Path, default=Path.home() / ".fhir/packages")
    parser.add_argument("--igpub", type=Path, default=ROOT / "target/debug/igpub")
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
        packages = home / ".fhir/packages"
        missing = [
            p
            for p in PACKAGES
            if not (args.cache / p / "package/package.json").is_file()
        ]
        require(not missing, f"Missing cached packages: {missing}")
        for package in PACKAGES:
            shutil.copytree(args.cache / package, packages / package)
        primary = publish(
            jar,
            home,
            "r4",
            {"valid": 0, "both": 0, "missing-date": 1, "missing-local": 1},
        )
        check(binary, "r4", primary)
        package = packages / "example.clinic#0.1.0/package"
        # Require the versioned package extracted from the archive, not the auto-installed dev copy.
        dev = packages / "example.clinic#dev"
        if dev.exists():
            shutil.rmtree(dev)
        consumer = publish(jar, home, "consumer", {"reader": 0})
        check(binary, "consumer", consumer, ["--package-dir", package])


if __name__ == "__main__":
    main()
