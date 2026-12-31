"""Reconstruct comparable, offline JSON inputs for the mCODE STU4 site benchmark."""

import argparse
import html
import json
import re
import shutil
import subprocess
import tarfile
from pathlib import Path

from reference import SHA256, require
from smart import FLAGS
from us_core import SUPPORT, digest, run

SOURCE = "543477b5585f2dcc717820a2bea141ea85f03012"
ARCHIVE = "e603283bafa508a3705ad022bce95bba1fbd0b8b3b87b978e7412813b7bc1778"


def menu(config):
    # The pinned sushi-config.yaml uses a flat list with one level of submenus.
    out = ['<ul class="nav navbar-nav">']
    group = False
    for line in config.split("\nmenu:\n", 1)[1].splitlines():
        if not line.strip():
            continue
        label, sep, href = line.strip().partition(":")
        depth = len(line) - len(line.lstrip())
        require(sep and depth in (2, 4), f"Unexpected menu line {line}")
        if depth == 2 and group:
            out.append("</ul></li>")
            group = False
        label = html.escape(label)
        if not href.strip():
            group = True
            out.append(
                f'<li class="dropdown"><a data-toggle="dropdown" class="dropdown-toggle" href="#">{label}<b class="caret"></b></a><ul class="dropdown-menu">'
            )
        else:
            out.append(f'<li><a href="{html.escape(href.strip())}">{label}</a></li>')
    if group:
        out.append("</ul></li>")
    return "\n".join([*out, "</ul>"])


def diagrams(source, jar, out):
    import tempfile

    require(digest(jar) == SHA256, "Expected HL7 Publisher 3.0.12")
    with tempfile.TemporaryDirectory() as work:
        tmp = Path(work)
        for path in (source / "input/images-source").glob("*.plantuml"):
            shutil.copyfile(path, tmp / path.name)
        subprocess.run(
            [
                "java",
                "-Djava.awt.headless=true",
                "-DPLANTUML_SECURITY_PROFILE=SANDBOX",
                "-cp",
                jar.resolve(),
                "net.sourceforge.plantuml.Run",
                "-tsvg",
                "-nometadata",
                *sorted(tmp.glob("*.plantuml")),
            ],
            check=True,
            cwd=tmp,
        )
        require(len(list(tmp.glob("*.svg"))) == 6, "Expected six diagrams")
        for path in tmp.glob("*.svg"):
            shutil.copyfile(path, out / "input/includes" / path.name)


def aliases(resources, out):
    links = {}
    for key, v in resources.items():
        for label in (v.get("name"), v["id"]):
            if isinstance(label, str) and re.fullmatch("[A-Za-z0-9.-]+", label):
                links.setdefault(
                    label.lower(), f"[{label}]: {key.replace('/', '-')}.html"
                )
    (out / "input/includes/fsh-link-references.md").write_text(
        "\n".join(links.values()) + "\n"
    )


def prepare(source, archive, jira, jar, out):
    require(digest(archive) == ARCHIVE, "Expected hl7.fhir.us.mcode#4.0.0")
    require(
        subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=source, text=True
        ).strip()
        == SOURCE,
        "Check out the mCODE 4.0.0 tag",
    )
    out.mkdir()
    for name in ["ig.ini", "exp-params.json"]:
        shutil.copyfile(source / name, out / name)
    for name in [
        "custom-template",
        "input/pagecontent",
        "input/includes",
        "input/images",
        "input/attachments",
    ]:
        shutil.copytree(source / name, out / name)
    shutil.copyfile(
        source / "input/ignoreWarnings.txt", out / "input/ignoreWarnings.txt"
    )
    (out / "input-cache").mkdir()
    shutil.copyfile(jira, out / "input-cache/jiraspec.xml")
    meta = out / "custom-template/package/package.json"
    spec = json.loads(meta.read_bytes())
    spec["dependencies"]["hl7.fhir.template"] = "2.2.0"
    meta.write_text(json.dumps(spec, indent=2))
    (out / "input/includes/menu.xml").write_text(
        menu((source / "sushi-config.yaml").read_text())
    )
    folder = out / "fsh-generated/resources"
    folder.mkdir(parents=True)
    resources = {}
    with tarfile.open(archive) as t:
        for m in t:
            if not re.fullmatch(r"package/(example/)?[A-Za-z]+-.*\.json", m.name):
                continue
            v = json.load(t.extractfile(m))
            key = v["resourceType"] + "/" + v["id"]
            require(
                key not in resources and re.fullmatch("[A-Za-z]+/[A-Za-z0-9.-]+", key),
                key,
            )
            resources[key] = v
            if v.get("text", {}).get("status") in ("generated", "extensions"):
                v.pop("text")
            if v["resourceType"] == "StructureDefinition":
                require(v.get("differential", {}).get("element"), key)
                v.pop("snapshot", None)
    ig = resources["ImplementationGuide/hl7.fhir.us.mcode"]
    refs = ig["definition"]["resource"]
    require(
        len(resources) == 350
        and {r["reference"]["reference"] for r in refs}
        == set(resources) - {"ImplementationGuide/hl7.fhir.us.mcode"},
        "Resource inventory changed",
    )
    for ref in refs:
        ref.pop("extension", None)
    # The release includes publisher-added search paths for empty directories.
    ig["definition"]["parameter"] = [
        {"code": "path-resource", "value": "fsh-generated/resources"}
    ]
    aliases(resources, out)
    diagrams(source, jar, out)
    for key, v in resources.items():
        (folder / (key.replace("/", "-") + ".json")).write_text(
            json.dumps(v, ensure_ascii=False, indent=2)
        )


EXTRA = (
    "hl7.fhir.us.core#6.1.0",
    "hl7.fhir.uv.genomics-reporting#2.0.0",
    "hl7.fhir.uv.extensions.r4#5.2.0",
    "hl7.terminology.r4#6.2.0",
)


def benchmark(project, cache, jar, binary, work):
    work = work.resolve()
    work.mkdir()
    flags = [x for x in FLAGS if x != "-generation-off"]
    for name in ("java", "native"):
        home = work / (name + "-home")
        packages = home / ".fhir/packages"
        for pkg in (*SUPPORT, *EXTRA):
            shutil.copytree(cache / pkg, packages / pkg)
        folder = work / name
        shutil.copytree(project, folder)
        java = name == "java"
        cmd = (
            ["java", "-Xmx4g", f"-Duser.home={home}", "-jar", jar.resolve(), *flags]
            if java
            else [binary.resolve(), *flags, "-package-cache-folder", packages, "--json"]
        )
        stats = run(cmd, home, folder, java)
        (work / (name + ".json")).write_text(json.dumps(stats, indent=2) + "\n")
        print(name, stats, flush=True)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("source", "archive", "jira", "jar", "output"):
        cli.add_argument(name, type=Path)
    for name in ("cache", "binary", "work"):
        cli.add_argument("--" + name, type=Path)
    args = cli.parse_args()
    if any([args.cache, args.binary, args.work]) and not all(
        [args.cache, args.binary, args.work]
    ):
        cli.error("Provide --cache, --binary and --work together")
    prepare(args.source, args.archive, args.jira, args.jar, args.output)
    if args.work:
        benchmark(args.output, args.cache, args.jar, args.binary, args.work)
