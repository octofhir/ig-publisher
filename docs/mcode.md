# mCODE 4.0.0 on igpub 0.0.2

This offline R4 development build exercises an oncology guide that depends on US Core and Genomics Reporting. The 0.0.1 CLI stopped at the SDC base of US Core QuestionnaireResponse. Version 0.0.2 builds the package, QA and site. Keep the Java Publisher for release validation.

See the [post-0.0.2 comparison](r4-qa.md) for the reference slicing and invariant fixes. The following results describe the 0.0.2 tag.

## Reproduce

Use Python 3.12+, an unpacked FHIR cache, the [Java Publisher 3.0.12 jar](https://github.com/HL7/fhir-ig-publisher/releases/tag/3.0.12), Java and Jekyll. The measured system used an Apple M1, Corretto 22.0.1 and Jekyll 4.3.4. Run from the repository root with fresh output directories.

```sh
cargo build --release --locked
git clone --depth 1 --branch 4.0.0 https://github.com/HL7/fhir-mCODE-ig mcode-src
curl -fL https://packages.fhir.org/hl7.fhir.us.mcode/4.0.0 -o mcode.tgz
curl -fL https://raw.githubusercontent.com/HL7/JIRA-Spec-Artifacts/master/xml/FHIR-us-mcode.xml -o jiraspec.xml
python3 -B scripts/mcode.py mcode-src mcode.tgz jiraspec.xml publisher.jar prepared \
  --cache "$HOME/.fhir/packages" --binary target/release/igpub --work pair
python3 -B scripts/mcode_compare.py pair/java pair/native > comparison.json
```

The preparation script checks the [tag revision](https://github.com/HL7/fhir-mCODE-ig/tree/543477b5585f2dcc717820a2bea141ea85f03012), package and jar. It copies the tagged pages, images, attachments, suppression list and local template. The base template is pinned to hl7.fhir.template 2.2.0. The [Jira input](https://github.com/HL7/JIRA-Spec-Artifacts/blob/master/xml/FHIR-us-mcode.xml) can change. Its SHA-256 for this run was `37a64a5f2f86c23d8437e31fa71a392e1480de9473c28287317c43924a4242b4`.

The tag uses FSH. The prepared inputs use the published JSON from hl7.fhir.us.mcode#4.0.0, including release metadata. Preparation removes generated top-level text, 53 snapshots and generated guide reference extensions, normalizes the resource path, builds menu and Markdown aliases and renders six PlantUML images once. It preserves nested resources. This measures republication from JSON. It does not measure SUSHI, diagram generation or package downloads.

The runner copies the [US Core cache](us-core-site.md) plus US Core 6.1.0, Genomics Reporting 2.0.0, THO R4 6.2.0 and Extensions R4 5.2.0 into separate homes. Both commands use `-ig . -no-sushi -tx n/a -no-network`. Java has a 4 GiB heap limit and the same temporary include directory workaround as US Core. Its template may attempt network access. Native builds use the unpacked cache. Omitting all three named options prepares the input only.

## Comparison

One wall-clock sample per publisher on the same machine under varying background load. The runner measures elapsed time and CPU with wait4. RSS is the peak reported for the process, not the total memory of the whole process tree.

| Measure | Java 3.0.12 + Jekyll | igpub 0.0.2 + Maki |
| --- | ---: | ---: |
| Elapsed seconds | 186.18 | 41.73 |
| CPU seconds | 311.51 | 15.74 |
| Peak RSS in MiB | 3,095.8 | 298.8 |
| Package bytes | 1,037,829 | 971,050 |
| Resources including guide | 350 | 350 |
| English HTML pages | 2,089 | 2,089 |
| Snapshot elements in 53 profiles | 2,763 | 2,763 |
| Usage links with role | 386 | 386 |
| Choice rows | 591 | 591 |
| Slicing descriptions | 178 | 178 |
| QA errors excluding broken links | 117 | 192 |
| Warnings | 882 | 661 |
| Hints | 467 | 326 |
| Publisher-reported broken links | 2,098 | 0 |
| Missing local destinations in shared scan | 11 | 0 |
| Unresolved fragments in shared scan | 2,088 | 0 |

Page names and titles match. All 53 profiles have the same ordered snapshot element IDs. The usage, choice and slicing comparisons agree. The type inventory has 4,336 rows. Some extension cells expose value types where Java displays a complex extension. The native build reports 32 ambiguous slice matches (FS1008). The two QA reports share 115 error locations counting multiplicity. The shared results are a regression baseline for this input.

## Scope and remaining differences

- The shared scanner checks the English pages. The Java template links to a stale Concept Maps slug on 2,088 pages. igpub maps the translated group label to the existing numbered anchor. Java's own broken-link count uses a different scope.
- The comparison checks snapshot element IDs in order, type links, choice variants, slicing, binding strengths and canonical URLs, selected invariant fields and usage roles. It does not prove clinical equivalence. All six examples and definitions ZIP inventories match by name. The two packages differ in long filenames for two MedicationAdministration examples. The accompanying OpenAPI and Schematron generators cover a subset of Java functionality.
- The two packages have the same 413 narrative locations including nested resources. Generated text differs and 113 status flags differ. igpub marks extensions displayed in its generated tables. The Java renderer uses different rules and specialized views.
- Diagnostics are compared by severity, location and multiplicity. The native validator still reports ambiguous reference slices, and the two publishers handle terminology, narrative targets, HTML checks and suppressions differently. No remote terminology validation was requested. Use Java for definitive QA.
- Local templates are limited to the pinned HL7 family and declarative files. Native builds do not run custom Ant tasks or Jekyll plugins. Use trusted guides and package caches.
