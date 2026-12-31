# R4 QA after the 0.0.2 release

For the subsequent narrative and link changes see [0.0.3](r4-003.md).

The full offline builds below use Java Publisher 3.0.12 and a release-mode igpub with [FHIRSchema 1b1cd4e](https://github.com/octofhir/fhirschema-rs/commit/1b1cd4eb0e83cd13f6c2c11541659515b492fd91). The published 0.0.2 binaries predate these changes.

## Results

The comparison counts visible issues by severity, source file, normalized path and multiplicity. Text, diagnostic codes, suppressed messages and link checks are outside this comparison. A match can include genuine validation errors.

| Guide | Shared issues | Java only | Native only | Errors | Warnings | Information |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| mCODE 4.0.0 | 1,466 | 0 | 0 | 117 | 882 | 467 |
| US Core 6.1.0 | 2,408 | 0 | 0 | 357 | 1,385 | 666 |

The mCODE baseline on 0.0.2 had 939 matches, 527 Java-only issues and 240 native-only issues. Java still reports 2,098 broken links on mCODE and 1,050 on US Core. The corresponding igpub counters are 0 and 799. The independent scan found no missing local files or unresolved fragments on the English pages of either native site. The two checks use different scopes. For example, igpub resolves the translated Concept Maps menu to the existing mCODE anchor. Java emitted a stale target on 2,088 pages.

mCODE suppression counts differ. Java suppressed 109 warnings and 53 hints, igpub suppressed 159 warnings and 26 hints. US Core suppressed 9 warnings and 18 hints on both sides. The fresh US Core Java run resolved two RFC 3986 identifier links to versioned THO pages that were unresolved in the earlier baseline. The narrative comparator checks those destinations.

## Validation and snapshots

- Reference slices with a profile discriminator on `resolve()` use actual local target structure. A missing target remains indeterminate. The publisher supplies resources by exact `Type/id` and never fetches references. An external or contained reference cannot select a standalone example by suffix.
- All 32 spurious FS1008 findings disappeared on mCODE. In a separate copy, the variant slice was constrained to 1..1 and the region-studied minimum to 1. Replacing the second Jenny M result with the first produced both expected FS1009 findings, two variants and zero regions. Unit tests also cover true overlaps and closed slicing.
- Derived constraints take precedence by key. Version-compatible extension profiles contribute their root invariants without replacing authored rules. R4 vital signs use the day-precision correction before local overlays.
- The comparators check element ID, invariant key, severity, expression and multiplicity. All 3,338 occurrences on 2,763 elements across 53 mCODE profiles and 3,624 occurrences on 3,074 elements across 59 US Core profiles agreed. These counts include repeated inherited rules across elements.
- The mCODE package audit still found different flags for `Observation.value[x].isModifier` in the metastatic cancer history profile and `Bundle.entry:cancerPatient.resource.isSummary` in the patient bundle. igpub preserves the authored modifier flag. Ten rendered type rows and 113 narrative status values differ. All 591 choice rows, 178 slicing descriptions and 386 usage links matched.

## Timings

One full build per tool on an Apple M1 with other compilation work on the host. Wall time includes contention. Input preparation, downloads and compilation are excluded. CPU time and peak RSS refer to the measured process. Background load varied, so comparisons of wall time are approximate.

| Guide | Tool | Wall seconds | CPU seconds | Peak RSS MiB |
| --- | --- | ---: | ---: | ---: |
| mCODE 4.0.0 | Java | 448.49 | 376.35 | 2,748 |
| mCODE 4.0.0 | igpub | 13.03 | 11.23 | 536 |
| US Core 6.1.0 | Java | 282.48 | 352.39 | 2,941 |
| US Core 6.1.0 | igpub | 17.25 | 16.03 | 460 |

## Reproduction

Use the prepared JSON inputs and caches described in the [mCODE instructions](mcode.md) and the [US Core site instructions](us-core-site.md). Both builds used `-ig . -no-sushi -tx n/a -no-network`, separate cache copies and full site generation. Java used Corretto 22.0.1, a 4 GiB heap limit and Jekyll 4.3.4. No live terminology service was used.

```sh
cargo build --release --locked
python3 -B scripts/mcode_compare.py mc/java mc/native > mc/report.json
python3 -B scripts/us_core_site.py us > us/report.json
```

Each tool directory should contain its own `output/`. Both commands fail on invariant changes and unmatched non-link issues. Retain the Java Publisher for production validation.
