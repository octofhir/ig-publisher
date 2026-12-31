# US Core 6.1.0 site comparison

See the [latest profile and full-site QA comparison](us-core-semantics.md). The measurements below describe the first Maki integration at `3822b29`.

The first supported site target is a local, English R4 guide with ready JSON, flat page names and the pinned HL7 template family used by [US Core 6.1.0](https://github.com/HL7/US-Core/tree/7dd8da082d9ece3a9cde209d7f5b792c082988c2). See the [package-only results](us-core.md) for the previous QA comparison.

## Build a site

Use the full unpacked FHIR cache. Preserve the template directories alongside `package/`, including `config.json`, `content/`, `includes/`, `layouts/` and `translations/` where provided. The template chain runs from `fhir2.base.template#1.1.1` through `hl7.base.template#2.2.0` to `hl7.fhir.template#2.2.0`. The native site renderer resolves `hl7.fhir.template#current` to that pinned version offline. The US Core comparison explicitly pins both copies. Include `hl7.fhir.pubpack#0.2.14/package/other` and the dependencies listed by the runner.

```sh
cargo build --release --locked
PYTHONPATH=scripts python3 -B -c 'from us_core import SUPPORT; print(*SUPPORT, sep="\n")'
target/release/igpub -ig /path/to/US-Core -no-sushi -tx n/a -no-network \
  -package-cache-folder "$HOME/.fhir/packages"
```

The [Maki site library](https://github.com/octofhir/maki/tree/eec335c20283e44f5702cc17b735af218b283b3c/crates/maki-site) renders Liquid includes and Markdown. The publisher supplies guide data, chapter navigation, resource fragments, static assets, downloads and the local link report. No Ruby, Node, Java or external publisher process is needed by the native binary. Use trusted inputs. HTML, authored narratives and JavaScript assets from the guide and its templates can run in the browser. The renderer skips Ant tasks and Jekyll plugins.

## Reproduce the comparison

Follow the [package setup](us-core.md#reproduce), install Jekyll on the Java runner's PATH and use an unused work directory. Publisher 3.0.12 needs an empty language include directory during startup, which the runner creates. Java template tasks may access external services despite the offline flags. Use `--jira-spec` with a saved Jira file for consistent inputs.

```sh
python3 -B scripts/us_core.py --site --source /tmp/US-Core-6.1.0 \
  --jar /path/to/publisher.jar --cache "$HOME/.fhir/packages" \
  --work /tmp/igpub-us-core-site --rounds 1
python3 -B scripts/us_core_site.py /tmp/igpub-us-core-site/1
```

The benchmark includes a warmup pair before measured rounds. To compare existing builds alone, pass a directory containing `java/output` and `native/output` to [us_core_site.py](../scripts/us_core_site.py). It checks the page set, titles, selected navigation targets, CSV row IDs, XLSX row counts, profile anchors, download inventories and local links. It reports differences in headings, JSON fields and links.

## Observed full builds

The figures below are for one completed Java run and one final Rust release run on the same Apple Silicon Mac, with separate project trees and package caches. Both used the source revision above, the same pinned packages, the Jira file documented in the package comparison and `-ig . -no-sushi -tx n/a -no-network`. Java used Corretto 22, a 4 GiB heap limit and Jekyll 4.3.4. The native run started with original package indexes, including older indexes without CodeSystem.content. The native reader resolves missing content metadata from the package without requiring prior Java processing.

| Measure | Java 3.0.12 + Jekyll | igpub + Maki |
| --- | ---: | ---: |
| Wall time, seconds | 507.45 | 11.62 |
| CPU time, seconds | 388.16 | 10.11 |
| Peak RSS from wait4, MiB | 2,690 | 410 |
| Top-level HTML pages in en/ | 2,365 | 2,365 |
| Matching root entry pages | 2,365 | 2,365 |
| Artifacts | 392 | 392 |
| JSON, XML and Turtle sets | 393 | 393 |
| Distinct local links by source and target including fragment | 171,083 | 164,609 |
| Missing file links in shared scan | 144 | 0 |
| Missing fragment links in shared scan | 5 | 0 |
| Errors / warnings / hints in qa.json | 357 / 1,385 / 666 | 269 / 965 / 463 |
| Publisher-specific broken-links field | 1,050 | 0 |

Timing covers process start through exit. It excludes compilation, preparation and the comparison. Peak RSS measures a process. The tool does not sum memory across the Java and Ruby process tree. Both the work performed and the coverage of diagnostics differ. These single samples cannot establish a general performance ratio.

## What matches and what differs

* All English guide page paths and HTML titles match. The index, terminology, examples, profiles and extensions, and USCDI pages have the same sets of local destination pages. Root entry pages are separate from the English count. Six additional Java QA HTML files are outside that count.
* All 59 snapshots have the same 3,074 ordered element IDs. The native dictionaries include anchors for them. JSON and XML resource identities agree, including the suppressed ID on the discharge summary. The six definitions and examples archives match by entry name. Independent checks parsed all 393 native Turtle files and opened 60 generated spreadsheets. Archive contents and RDF semantics can still differ.
* Browser checks covered the root redirect, Patient snapshot tab, 36 ValueSet links on the terminology page and the 392-row artifact table. The shared static scan inspects local href and src attributes on the English pages and checks fragments pointing to other scanned pages. It excludes external links and JavaScript-generated navigation.
* The builds share 163,869 links. Java has 7,214 additional links and the native build has 740 additional links. Heading sequences differ on 112 pages. Native resource renderers use different tables, narrative wording, history and cross-reference views. JSON differences include narrative text, profile mappings, bindings, constraints and snapshot annotations. The generated Schematron, OpenAPI and version comparison outputs cover a subset of the reference behavior.
* Full-site QA parity remains open. Java performs additional HTML and publication checks. Its internal link count has a different scope from the shared scan. A native report with zero broken local links can still contain resource validation errors. Keep Java for release checks, arbitrary template families, multilingual builds and publication workflows.
