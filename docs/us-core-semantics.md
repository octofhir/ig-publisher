# US Core 6.1.0 profile rendering and full-site QA

This follow-up to the [first site comparison](us-core-site.md) checks rendered English R4 HTML, expansion downloads and visible diagnostics. The native build reads guide inputs and package caches independently of Java output.

## Reproduce

Use the [site runner and package setup](us-core-site.md#reproduce-the-comparison) with [US Core commit 7dd8da0](https://github.com/HL7/US-Core/tree/7dd8da082d9ece3a9cde209d7f5b792c082988c2), separate copies of the same 22 packages and `hl7.fhir.template#2.2.0`. Both runs used `-ig . -no-sushi -tx n/a -no-network` and the same saved Jira specification (SHA-256 `f5f61885ef3dd53d249753a3893d9b2900b4608c34a2dec995d628c22464cf0a`). Java Publisher 3.0.12 ran on Corretto 22 with a 4 GiB heap limit and Jekyll 4.3.4. The release build pins [Maki 490c36a](https://github.com/octofhir/maki/commit/490c36a1baa1d6113f91031bd6423f7e5fb2bcfe).

For completed builds with `java/output` and `native/output` inside one directory, run the full regression check or inspect the profile and QA diff alone.

```sh
python3 -B scripts/us_core_site.py /path/to/pair > comparison.json
python3 -B scripts/us_core_render.py /path/to/pair/java /path/to/pair/native > rendering.json
```

The full check writes details before failing on profile field differences, changed expansion code sets, mismatched non-link diagnostics, native-only findings or unexplained Java findings. Its HTML extractors target these template versions.

## Rendered profiles

All 59 profiles had the same ordered snapshot IDs across 3,074 elements. The HTML check keys each tab by profile and each element by its rendered anchor, including grouping rows. All checked fields matched.

| View | Tabs | Anchors | Invariant IDs per tab, summed | Binding keys per tab, summed |
| --- | ---: | ---: | ---: | ---: |
| Key Elements | 49 | 987 | 480 | 375 |
| Differential | 59 | 602 | 29 | 102 |
| Snapshot | 59 | 2,920 | 554 | 790 |
| Total | 167 | 4,509 | 1,063 | 1,267 |

The comparison covers displayed cardinality and Must Support, invariant grade and expression, binding strength and clipboard canonical URL. It normalizes text whitespace. It does not establish equivalence of every type, slice description, invariant application path, narrative, snapshot field or style.

The expansion bundles agree on 16 distinct ValueSet URLs and 1,039 system/code pairs summed across those sets. Java emitted 32 entries with repeated expansions. Native emits one per URL, checks the JSON against XML and ships both as individual ZIP downloads. Offline results depend on cached expansions. Missing expansions can produce separate page and download errors.

## QA and performance

| Measure | Java + Jekyll | igpub + Maki |
| --- | ---: | ---: |
| Errors excluding broken links | 359 | 359 |
| Warnings | 1,385 | 1,385 |
| Hints | 666 | 666 |
| Suppressed warnings / hints | 9 / 18 | 9 / 18 |
| Broken links in QA | 1,053 | 799 |
| Visible findings including links | 3,463 | 3,209 |
| Wall time in seconds | 397.23 | 15.54 |
| CPU time in seconds | 366.06 | 13.50 |
| Peak process RSS in MiB | 2,901 | 448 |

One timed pair on an Apple Silicon Mac measured process launch through exit, excluding preparation, compilation and comparison. Peak RSS from wait4 does not sum concurrent processes. The earlier Java run produced 357 errors and 1,050 link findings. Two additional resource errors in this run refer to NamingSystem-uri.html in DocumentReference and Procedure. Compare against the paired run because Java target selection can vary.

The checker counts repeated diagnostics by severity, resource file and normalized path, or by site file and issue category or decoded link. General messages without locations share one bucket per severity. It reconciles both visible totals with qa.json. All 2,410 non-link findings and 799 canonical link occurrences matched with these keys. This comparison ignores wording and precise HTML line numbers. Native resource QA includes inferred relative narrative targets from terminology bindings, codes and identifiers, even where the rendered page uses text or an absolute URL. The canonical checks are offline and cannot verify live availability.

The remaining 254 Java link errors cover 126 CodeSystem, 111 ValueSet, five NamingSystem, nine download and three version comparison references. The independent scan confirmed each source and missing target or fragment. For 251 occurrences the same relative target is absent in the native page, including downloads with a corrected path. The three comparison pages exist in native output. A missing relative link can also reflect less narrative navigation. The counts alone do not establish better link coverage.

| English site inventory | Java | Native |
| --- | ---: | ---: |
| Pages with matching titles | 2,365 | 2,365 |
| Artifacts | 392 | 392 |
| Resource serializations per format | 393 | 393 |
| Distinct local links by source, target and fragment | 171,086 | 165,977 |
| Missing local file links | 147 | 0 |
| Broken local fragments | 5 | 0 |

The static scan checks local href and src attributes on top-level English pages, excluding external URLs and script-generated links. The sites share 164,105 local links. Java has 6,981 additional links and native has 1,872. Heading sequences differ on 68 pages. Full-site parity remains open for navigation, generated content, online terminology and publication workflows. Keep Java for release checks.
