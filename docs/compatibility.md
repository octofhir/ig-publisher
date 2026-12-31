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

The consumer reads the extracted Java package. The test removes the automatically installed development copy before building the consumer. Passing this comparison establishes per-example error counts for these inputs only. Native package production, complete QA parity and Java consumption of a native archive remain open.

### Reproduction note for a site build

The JSON fixtures omit the optional page tree. In a separate test with a toc.html root and index.html child, Publisher 3.0.12 with fhir2.base.template 1.1.1 and generation disabled stopped while writing `temp/pages/_includes/en/toc.xml`. The observed run wrote an exception in QA without producing a package. Retest this combination separately when implementing page generation.
