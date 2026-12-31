# Narrative links and profile rendering in igpub 0.0.1

Follow the [site setup](us-core-site.md) and use the [same US Core 6.1.0 revision, templates, flags and Jira specification](us-core-semantics.md). The two fresh offline builds used separate project directories and package caches. Java Publisher 3.0.12 ran on Corretto 22 with Jekyll 4.3.4. The Rust release binary used Maki. No Java output is read during native generation.

```sh
python3 -B scripts/us_core_site.py /path/to/pair > comparison.json
python3 -B scripts/us_core_semantics.py /path/to/pair/java /path/to/pair/native > links.json
```

The pair directory contains java/output and native/output. The first command includes the second comparison and fails on regressions in the checked fields.

## What matched

| Checked data | Java | Native | Shared |
| --- | ---: | ---: | ---: |
| Anchor rows and ordered type links | 4,509 | 4,509 | 4,509 |
| Choice child names and type links | 1,326 | 1,326 | 1,326 |
| Slicing order, rules and discriminators | 241 | 241 | 241 |
| Reverse usage relationships | 513 | 516 | 513 |
| Resolvable relative narrative page links | 1,603 | 2,150 | 1,603 |
| Selected terminology links after excluding unresolved local targets | 168 | 1,343 | 168 |

The checks span 59 StructureDefinitions, 167 tabs and 100 StructureDefinition, ValueSet and CodeSystem pages with usage sections. Reverse links are keyed by source, role where displayed, and target. Three more PRAPARE Observation examples are linked in the native screening assessment profile. Java shows the first 50 of 53 examples.

The narrative check parses top-level text.div in the English resource JSON and compares distinct source and href pairs. It tests local HTML page and fragment existence. All supplied narrative XML parsed. Java also emitted 29 unresolved relative targets, including 26 terminology references. Native emitted none. For example, the THO condition-category code system and the guide's condition-category have different canonical URLs. The native renderer keeps those separate.

The terminology check includes local CodeSystem and ValueSet pages, THO, VSAC, LOINC and SNOMED links. It normalizes LOINC host scheme and trailing slashes. It does not query remote servers. Native adds links to codings, systems and the implementation guide resource inventory. More links do not imply equivalent clinical text. Authored XHTML is preserved. Wording, field presentation, bundle entries, unlinked values, type descriptions and other external references are outside this comparison.

## Measurements and remaining differences

| Measure | Java + Jekyll | igpub + Maki |
| --- | ---: | ---: |
| Elapsed seconds | 235.95 | 15.43 |
| CPU seconds | 321.69 | 13.55 |
| Peak process RSS, MiB | 3,029 | 439 |
| QA errors excluding broken links | 359 | 359 |
| Warnings | 1,385 | 1,385 |
| Hints | 666 | 666 |
| QA broken links | 1,054 | 799 |
| Unique missing local targets in the site scan | 148 | 0 |
| Broken local fragments in the site scan | 5 | 0 |

A single timed pair on an Apple Silicon Mac measured process start to exit. It excludes compilation and comparison. RSS is per process. All 2,410 non-link QA findings matched at the normalized locations described in the [QA methodology](us-core-semantics.md). All 799 native broken-link findings were present in Java. Of the 255 additional Java occurrences, 252 use a relative link absent on the corresponding native page and three resolve locally in native output.

Both sites contain 2,365 English pages and 392 artifacts. Heading sequences differ on 68 pages. The local scan found 164,149 shared links, 6,938 Java-only links and 1,992 native-only links. This is an offline development preview. Retain Java for release publication, remote terminology, general template execution and final validation.
