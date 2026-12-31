# US Core 6.1.0 with the generation step disabled

The [US Core source tree](https://github.com/HL7/US-Core/tree/7dd8da082d9ece3a9cde209d7f5b792c082988c2) provides 209 definitions, 183 examples and one generated ImplementationGuide. Both builds use these R4 JSON inputs unchanged. The runner replaces the floating template reference in each copy of `ig.ini` with `hl7.fhir.template#2.2.0`. It never installs a reference US Core 6.1.0 package.

For the separate comparison with site generation enabled, see [US Core with Maki and HL7 templates](us-core-site.md).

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

The HL7 template may fetch [the US Core Jira specification](https://github.com/HL7/JIRA-Spec-Artifacts/blob/master/xml/FHIR-us-core.xml) even with `-no-network`. To use a saved copy, pass `--jira-spec /path/to/FHIR-us-core.xml`. Otherwise the runner shares the external XML input from the Java warmup, if available. It checks SHA-256 after each run. The comparison below used `f5f61885ef3dd53d249753a3893d9b2900b4608c34a2dec995d628c22464cf0a`. Without this file a standalone native run omits one Jira warning. Native builds never fetch the file.

The runner exports tracked files with Git, gives the tools separate copies of the same pinned packages and creates a new project and process on every invocation. Round zero warms the caches. Subsequent rounds alternate the order. Process start through exit is timed, excluding preparation and comparison. The output `comparison.json` includes each sample, median wall time, CPU seconds (user plus system) and peak RSS in MiB from `wait4`. Java also executes templates, renders additional downloads and runs additional publication checks. Use the timings to estimate end-to-end cost for this command on the measured machine. They cannot isolate validator speed.

## Results on the pinned inputs

| Check | Result |
| --- | --- |
| Package layout | 399 matching paths, including example placement |
| Index | 210 entries, identical JSON index and SQLite ResourceList rows |
| Canonical links | 606 matching paths and 26 page targets |
| Profiles | 59 equal differentials, 3,074 ordered snapshot elements |
| Invariants | 3,624 matching occurrences by key, severity and FHIRPath expression |
| Validation summary before suppressions | 393 of 393 resources match on both errors and warnings |
| QA errors / warnings / hints | Both 269 / 965 / 463 |
| Suppressed warnings / hints | Both 9 / 18 |
| Visible findings | 1,697 matching file, severity and normalized location tuples, including duplicates |
| Nonempty XHTML narratives | 386 top-level resources including the guide, plus 5 Bundle entries |

The [comparison](../scripts/us_core_compare.py) checks manifest fields except the local output URL, date and Java's timestamp suffix on the description. Snapshot comparisons include IDs, paths, slice names and discriminators, cardinality, base, modifier and Must Support flags, types and profiles, binding strength and URL, fixed values, patterns and content references. They do not establish byte equality or equivalent runtime enforcement of every invariant.

* The native snapshot has one additional `condition` link to `ele-1` at `QuestionnaireResponse.questionnaire.extension:url`. Both snapshots carry the invariant. The Java engine corrects the R4 `vitalsigns` day-precision check. Native expansion applies that correction only to the original core `vs-1` expression.
* The native renderer preserves 110 existing top-level narratives. It adds 276 top-level narratives including `DiagnosticReport/cbc`, which has `text.status=generated` without a `div`, and five narratives inside Bundles. The renderer escapes values, shows coded data, quantities, references, profile constraints and extensions, and skips `Binary`, `Parameters` and resources selected by `no-narrative`. The comparison parses each XHTML root and checks coverage and preservation. It records 33 differences in `generated` versus `extensions` status. XHTML layout and wording differ.
* The guide lacks workgroup declarations. Both tools report 210 missing owning committees. Other errors include missing OIDs, invalid Bundle URLs, offline terminology checks and a mismatched concept count. An unavailable CodeSystem release does not establish that the supplied code is invalid.
* The visible QA comparison reads Java's `qa.txt` detail sections and native `qa.json`. It groups build-level diagnostics separately, treats OID checks on `identifier` as resource-level and maps a REST full URL mismatch to the enclosing Bundle entry. Diagnostic wording, rule IDs and OperationOutcome payloads can differ. The checks cover selected offline terminology, profile and publication rules. Matching this guide does not imply full Java QA compatibility on other guides.

To compare an existing pair without re-running either publisher, run `python3 -B scripts/us_core_compare.py /tmp/igpub-us-core-run/1`.
