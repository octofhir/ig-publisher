# US Core 6.1.0 with the generation step disabled

The [US Core source tree](https://github.com/HL7/US-Core/tree/7dd8da082d9ece3a9cde209d7f5b792c082988c2) provides 209 definitions, 183 examples and one generated ImplementationGuide. Both builds use these R4 JSON inputs unchanged. The runner replaces the floating template reference in each copy of `ig.ini` with `hl7.fhir.template#2.2.0`. It never installs a reference US Core 6.1.0 package.

## Reproduce

Use Python 3.12 or later with SQLite deserialization on macOS or Linux, Java (tested with Corretto 22), the [3.0.12 publisher JAR](https://github.com/HL7/fhir-ig-publisher/releases/tag/3.0.12) and a local FHIR cache. The [runner](../scripts/us_core.py) verifies the JAR digest. It expects unpacked packages at `CACHE/packageId#version/package/package.json`. The list includes prior US Core releases requested by the guide.

```sh
git clone --depth 1 --branch 6.1.0 https://github.com/HL7/US-Core.git /tmp/US-Core-6.1.0
cargo build --release --locked
PYTHONPATH=scripts python3 -B -c 'from us_core import SUPPORT; print(*SUPPORT, sep="\n")'
python3 -B scripts/us_core.py --source /tmp/US-Core-6.1.0 \
  --jar /path/to/publisher.jar --cache "$HOME/.fhir/packages" \
  --work /tmp/igpub-us-core-run --rounds 3
```

Choose a fresh work directory and allow several GB of space. The Java template executes in the local user account. Only run trusted inputs. Both commands use `-ig . -generation-off -no-sushi -tx n/a -no-network`. The Java process has a 4 GiB heap limit. A helper creates the empty directory `temp/pages/_includes/en` during startup for the Java 3.0.12 page tree writer.

The runner exports tracked files with Git, gives the tools separate copies of the same pinned packages and creates a new project and process on every invocation. Round zero warms the caches. Subsequent rounds alternate the order. Process start through exit is timed, excluding preparation and comparison. The output `comparison.json` includes each sample, median wall time, CPU seconds (user plus system) and peak RSS in MiB from `wait4`. Java also executes templates, creates narratives, renders additional downloads and runs more QA checks. Use the timings to estimate end-to-end cost for this command on the measured machine. They cannot isolate validator speed.

## Results on the pinned inputs

| Check | Result |
| --- | --- |
| Package layout | 399 matching paths, including example placement |
| Index | 210 entries, identical JSON index and SQLite ResourceList rows |
| Canonical links | 606 matching paths and 26 page targets |
| Profiles | 59 equal differentials, 3,074 ordered snapshot elements |
| Invariants | 3,624 matching occurrences by key, severity and FHIRPath expression |
| Resource error counts | 392 of 393 match |
| QA errors / warnings / hints | Java 269 / 965 / 463, native 270 / 403 / 83 |

The [comparison](../scripts/us_core_compare.py) checks manifest fields except the local output URL, date and Java's timestamp suffix on the description. Snapshot comparisons include IDs, paths, slice names and discriminators, cardinality, base, modifier and Must Support flags, types and profiles, binding strength and URL, fixed values, patterns and content references. They do not establish byte equality or equivalent runtime enforcement of every invariant.

* The native snapshot has one additional `condition` link to `ele-1` at `QuestionnaireResponse.questionnaire.extension:url`. Both snapshots carry the invariant. The Java engine corrects the R4 `vitalsigns` day-precision check. Native expansion applies that correction only to the original core `vs-1` expression.
* The example `DiagnosticReport/cbc` declares generated text without a `div`. Java generates a narrative. Native QA reports the missing required field. The comparison allows this one known error difference and fails on new discrepancies.
* The guide lacks workgroup declarations. Both tools report 210 missing owning committees. Other errors include missing OIDs, invalid Bundle URLs, offline terminology checks and a mismatched concept count. An unavailable CodeSystem release does not establish that the supplied code is invalid.
* The native publisher omits Java's narrative generation and parts of its terminology, template, mapping and publication checks. Warning counts differ on 352 resources. The Java run suppresses nine warnings and 18 hints, while native suppression matches none in this guide. The report records per-resource error and warning deltas, changed top-level fields and the remaining condition link.

To compare an existing pair without re-running either publisher, run `python3 -B scripts/us_core_compare.py /tmp/igpub-us-core-run/1`.
