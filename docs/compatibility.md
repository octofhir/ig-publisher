# Compatibility milestones

Target the behavior of [HL7 IG Publisher 3.0.12](https://github.com/HL7/fhir-ig-publisher/releases/tag/3.0.12) for named modes and inputs. The first target is the R4 JSON workflow with generation disabled. A successful process exit alone is insufficient to establish compatibility.

| Milestone | Evidence needed |
| --- | --- |
| Reference | Record the fixture inputs, template and package versions, expected example failures, archive layout and exit status. Reproduce with an isolated cache. |
| Read-only checks | Detect both intentional example errors and accept the other two. Recheck after correcting the examples. A missing profile or unavailable dependency must be visible. |
| Package and QA | Compare effective constraints, resource roles, package indexes, validation summaries and QA. Install the native archive into a clean cache and build the dependent guide with Java. |
| FSH | Compare SUSHI and Maki outputs through both publishers. Preserve slicing, local type constraints, inline references and IG resource membership. Report unapplied rules with source locations. |
| Site | Verify a pinned template family, generated fragments, narrative tables, HTML links and downloadable archives. |
| Further compatibility | Test clean versus incremental rebuilds, more FHIR releases, template families and script integration separately. Exercise release publication on a disposable copy of a site. |

The [clinic guide](../fixtures/r4) deliberately contains invalid examples. The [consumer](../fixtures/consumer) contains a valid patient that refers to the package by canonical URL. Neither guide references patient data from a real system.

## Reproduce the R4 comparison

The optional [reference runner](../scripts/reference.py) needs Python 3.12+, Java and the [3.0.12 publisher JAR](https://github.com/HL7/fhir-ig-publisher/releases/tag/3.0.12). These are test dependencies only. The runner verifies the JAR digest, copies the exact eight package directories listed in the script from an existing FHIR cache and sets an isolated Java user home. Use trusted package sources, including the pinned template. Java runs its template tasks. The test does not install dependencies or run Jekyll.

```sh
cargo build --locked
python3 scripts/reference.py --jar /path/to/publisher.jar --cache "$HOME/.fhir/packages"
```

For each fixture the runner invokes Java with `-ig . -generation-off -no-sushi -tx n/a -no-network`. It reads the total number of errors from `output/qa.json` and the per-patient counts from `package/other/validation-summary.json` inside `output/package.tgz`. The reference command can return zero despite QA errors. The native check returns one when it reports errors.

| Record | Expected errors | Reason |
| --- | ---: | --- |
| valid | 0 | A date and one local identifier |
| both | 0 | Local and optional regional identifiers |
| missing-date | 1 | Inherited Patient.birthDate minimum |
| missing-local | 1 | Required local slice absent |
| reader | 0 | Profile resolved from the exact package version |

The consumer reads the extracted Java package. The test removes the automatically installed development copy before building the consumer. Passing this comparison establishes per-example error counts for these inputs only. Use the additional test below for native packaging.

## E2 · Native package to Java consumer

Use the same dependencies as above and a Python build with SQLite deserialization support.

```sh
cargo build --locked
python3 scripts/reference.py --interop --jar /path/to/publisher.jar --cache "$HOME/.fhir/packages"
```

1. The runner builds the reference producer with Java 3.0.12. It checks the JAR digest and compares patient errors with `igpub check`.
2. The standalone Rust binary builds a separate copy of the same inputs with generation disabled. The runner compares all 15 archive paths, JSON index, SQLite ResourceList rows, package identity and dependencies, canonical path map, resource error counts and selected QA fields.
3. It compares each snapshot row in order for `id`, `path`, `base`, `min`, `max`, `sliceName`, `fixedUri` and `slicing`. The parent has 45 elements and the child has 63. The check does not assert byte equivalence, reference target version suffixes, narrative or all type extensions.
4. Each Java consumer receives a new user home with the eight pinned support packages. The only clinic dependency is extracted from the native archive as `example.clinic#0.1.0`. Java must finish, emit its own package and QA, and report zero errors on the original reader.
5. In another home the runner removes the reader's birth date and changes its identifier system to regional. It requires two Java errors and checks the OperationOutcome for the inherited minimum and local slice. The repository fixtures stay unchanged.

The fast Rust tests use a small synthetic core for offline CI. The Java test requires the full R4 core and is run separately.

### Boundaries of the comparison

The native producer validates the source guide and resources, warns about missing terminology OIDs and profiles without direct examples, and checks the supported differential merges. Its clinic QA has two errors, three warnings and zero hints. Java reports two errors, four warnings and six hints. The extra Java warning concerns unavailable BCP 47 terminology for `en`. Native QA does not reproduce Java informational messages, suppression handling, template lifecycle or link checks. A zero in an unsupported category conveys no coverage.

The packaged guide defaults to English with the pinned base template. Its implicit dependencies are HL7 Terminology R4 7.6.0 and Extensions R4 5.4.1 unless overridden. Only explicit local dependencies participate in native validation. The offline package contains canonical page mappings for consumers. No HTML site is rendered. The Java-style switch subset is documented in the [CLI guide](../README.md#build-a-development-package).

### Reproduction note for a site build

The JSON fixtures omit the optional page tree. In a separate test with a toc.html root and index.html child, Publisher 3.0.12 with fhir2.base.template 1.1.1 and generation disabled stopped while writing `temp/pages/_includes/en/toc.xml`. The observed run wrote an exception in QA without producing a package. Retest this combination separately when implementing page generation.
