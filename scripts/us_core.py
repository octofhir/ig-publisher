"""Benchmark package or full-site builds of US Core 6.1.0 (Python 3.12+, macOS/Linux)."""

import argparse
import hashlib
import io
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tarfile
import threading
import time
from pathlib import Path

from reference import PACKAGES, ROOT, SHA256, require
from smart import FLAGS

REVISION = "7dd8da082d9ece3a9cde209d7f5b792c082988c2"
SUPPORT = (
    *PACKAGES,
    "hl7.base.template#2.2.0",
    "hl7.fhir.template#2.2.0",
    "hl7.fhir.r4.examples#4.0.1",
    "hl7.fhir.us.core#3.1.1",
    "hl7.fhir.us.core#4.0.0",
    "hl7.fhir.us.core#5.0.1",
    "hl7.fhir.uv.bulkdata#2.0.0",
    "hl7.fhir.uv.extensions.r4#1.0.0",
    "hl7.fhir.uv.sdc#3.0.0",
    "hl7.fhir.uv.smart-app-launch#2.1.0",
    "hl7.terminology.r4#5.0.0",
    "ihe.formatcode.fhir#1.1.0",
    "us.cdc.phinvads#0.12.0",
    "us.nlm.vsac#0.11.0",
)


def prepare(source, project):
    archive = subprocess.check_output(
        [
            "git",
            "archive",
            "--format=tar",
            REVISION,
            "ig.ini",
            "input",
            "fsh-generated",
        ],
        cwd=source,
    )
    with tarfile.open(fileobj=io.BytesIO(archive)) as t:
        t.extractall(project, filter="data")
    ini = project / "ig.ini"
    require("hl7.fhir.template#current" in ini.read_text(), "Unexpected template")
    ini.write_text(ini.read_text().replace("#current", "#2.2.0"))
    for folder, count in [
        ("input/resources", 209),
        ("input/examples", 183),
        ("fsh-generated/resources", 1),
    ]:
        require(
            len(list((project / folder).rglob("*.json"))) == count,
            f"Incomplete {folder}",
        )


def ensure_includes(project, done):
    # 3.0.12 deletes temp on startup, then expects this directory for toc.xml.
    parent = project / "temp/pages/_includes"
    while not done.wait(0.2):
        if parent.is_dir():
            try:
                (parent / "en").mkdir(exist_ok=True)
            except FileNotFoundError:
                pass


def run(cmd, home, project, java):
    log = project / "build.log"
    done = threading.Event()
    with log.open("wb") as stream:
        start = time.perf_counter()
        proc = subprocess.Popen(
            cmd,
            cwd=project,
            env={**os.environ, "HOME": str(home)},
            stdout=stream,
            stderr=subprocess.STDOUT,
        )
        if java:
            threading.Thread(
                target=ensure_includes, args=(project, done), daemon=True
            ).start()
        try:
            _, status, usage = os.wait4(proc.pid, 0)
            elapsed = time.perf_counter() - start
            proc.returncode = os.waitstatus_to_exitcode(status)
        finally:
            done.set()
            if proc.returncode is None:
                proc.kill()
                proc.wait()
    out = project / "output"
    require(
        proc.returncode == 0 and (out / "package.tgz").is_file(),
        f"Build failed, see {log}",
    )
    qa = json.loads((out / "qa.json").read_bytes())
    return {
        "wall_s": elapsed,
        "cpu_s": usage.ru_utime + usage.ru_stime,
        "rss_mib": usage.ru_maxrss / (1048576 if sys.platform == "darwin" else 1024),
        "package_bytes": (out / "package.tgz").stat().st_size,
        **{
            k: qa[k]
            for k in (
                "errs",
                "warnings",
                "hints",
                "broken-links",
                "suppressed-hints",
                "suppressed-warnings",
            )
        },
    }


def digest(path):
    with path.open("rb") as src:
        return hashlib.file_digest(src, "sha256").hexdigest()


def benchmark():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--cache", type=Path, default=Path.home() / ".fhir/packages")
    parser.add_argument("--jar", type=Path, required=True)
    parser.add_argument("--igpub", type=Path, default=ROOT / "target/release/igpub")
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--jira-spec", type=Path, help="Local copy of FHIR-us-core.xml")
    parser.add_argument(
        "--site",
        action="store_true",
        help="Run Jekyll for Java and Maki for igpub, then compare sites",
    )
    parser.add_argument("--rounds", type=int, default=3)
    args = parser.parse_args()
    require(args.rounds > 0, "Expected at least one measured round")
    jar = args.jar.resolve(strict=True)
    binary = args.igpub.resolve(strict=True)
    require(digest(jar) == SHA256, "Expected Java Publisher 3.0.12")
    root = args.work.resolve()
    root.mkdir()
    project = root / "source"
    prepare(args.source, project)
    spec = Path("input-cache/jiraspec.xml")
    if args.jira_spec:
        (project / spec).parent.mkdir(exist_ok=True)
        shutil.copyfile(args.jira_spec, project / spec)
    flags = [f for f in FLAGS if not args.site or f != "-generation-off"]
    report = {
        "source": REVISION,
        "publisher": "3.0.12",
        "jar_sha256": SHA256,
        "igpub_sha256": digest(binary),
        "platform": platform.platform(),
        "java_version": subprocess.check_output(
            ["java", "-version"], stderr=subprocess.STDOUT, text=True
        ).splitlines()[0],
        "flags": flags,
        "packages": SUPPORT,
        "warmup": {},
        "samples": [],
    }
    # Separate caches prevent Java's generated #dev package and regenerated
    # indexes from leaking into the native build.
    commands = {}
    for tool in ("java", "native"):
        home = root / (tool + "-home")
        cache = home / ".fhir/packages"
        for package in SUPPORT:
            shutil.copytree(args.cache / package, cache / package)
        commands[tool] = (
            ["java", "-Xmx4g", f"-Duser.home={home}", "-jar", jar, *flags]
            if tool == "java"
            else [binary, *flags, "-package-cache-folder", cache, "--json"]
        )

    def save():
        (root / "comparison.json").write_text(json.dumps(report, indent=2) + "\n")

    for i in range(args.rounds + 1):
        pair = {}
        for tool in ["native", "java"] if i % 2 else ["java", "native"]:
            home = root / (tool + "-home")
            p = root / str(i) / tool
            shutil.copytree(project, p)
            require(
                digest(binary) == report["igpub_sha256"],
                "Binary changed between samples",
            )
            print(f"Starting {i}/{tool}", flush=True)
            pair[tool] = run(commands[tool], home, p, tool == "java")
            print(pair[tool], flush=True)
            # The Java template may fetch a Jira artifact list even in offline mode.
            # Share only that input when a local copy was not supplied.
            if (
                i == 0
                and tool == "java"
                and not args.jira_spec
                and (p / spec).is_file()
            ):
                (project / spec).parent.mkdir(exist_ok=True)
                shutil.copyfile(p / spec, project / spec)
            if (project / spec).is_file():
                report["jira_sha256"] = digest(project / spec)
                require(
                    (p / spec).is_file() and digest(p / spec) == report["jira_sha256"],
                    f"Jira input changed in {p}",
                )
            dev = home / ".fhir/packages/hl7.fhir.us.core#dev"
            if dev.exists():
                dev.rename(p / "dev")
        if i:
            report["samples"].append(pair)
        else:
            report["warmup"] = pair
        save()
    report["median"] = {
        tool: {
            field: statistics.median(pair[tool][field] for pair in report["samples"])
            for field in ("wall_s", "cpu_s", "rss_mib")
        }
        for tool in commands
    }
    save()
    if args.site:
        from us_core_site import compare_pair as compare
    else:
        from us_core_compare import compare

    report["comparisons"] = [compare(root / str(i)) for i in range(1, args.rounds + 1)]
    save()
    print(report["median"])


if __name__ == "__main__":
    benchmark()
