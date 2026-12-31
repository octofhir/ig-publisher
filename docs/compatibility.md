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

The native clinic producer reports two errors, four warnings and three hints. Java reports two errors, four warnings and six hints. The native checks include missing terminology OIDs, profile example coverage and the availability of the language code system. The package-only build skips template execution and link checks.

## SMART App Launch 2.2.0

The [pinned SMART source](https://github.com/HL7/smart-app-launch/tree/3aea9cc057629a437e1fefda433660aed60abc80) has 19 R4 JSON resources including the IG, six constraint profiles and seven examples. The [runner](../scripts/smart.py) exports the tracked inputs from Git, pins the SMART template's parent to `hl7.fhir.template#2.2.0` in both copies, and never runs the repository's launcher. Java uses the pinned parent templates. Native builds run without template scripts. Both use `-generation-off -no-sushi -tx n/a -no-network`.

Use a trusted FHIR cache containing the exact directories in `SUPPORT`, including the eight `PACKAGES` from the clinic runner. The comparison needs Git, Python 3.12+ with SQLite deserialization, the pinned JAR and a new work directory. The runner keeps separate Java homes and all output artifacts for inspection.

```sh
cargo build --locked
git clone https://github.com/HL7/smart-app-launch.git /tmp/smart-source
python3 scripts/smart.py --source /tmp/smart-source --jar /path/to/publisher.jar --cache "$HOME/.fhir/packages" --work /tmp/smart-comparison
```

Publisher 3.0.12 failed on the page tree with `NoSuchFileException` for `temp/pages/_includes/en/toc.xml`. The runner creates the missing temporary directory after Java starts. It leaves the page tree in place. The original scenario uses every authored resource unchanged.

| Input | Java errors | Native errors | Warnings each | Java hints | Native hints |
| --- | ---: | ---: | ---: | ---: | ---: |
| Original | 5 | 5 | 16 | 20 | 17 |
| Negative control | 8 | 8 | 17 | 20 | 17 |
| Corrected control | 0 | 0 | 16 | 19 | 17 |

- Both publishers flag `laboratory` in `Bundle/example1` against `organization-type` 2.0.1 and missing OIDs on one CodeSystem and three ValueSets. OID checks contribute to publication QA separately from resource validation inside the archive.
- The negative control adds a second `Basic.code.coding`, removes the required launch URL input on one Task and supplies a string in place of a URL on another. The corrected control starts from the original, uses `prov` instead of `laboratory` and adds four synthetic UUID-derived OIDs. These edits are for the test copies only.
- The comparison checks the 25 archive paths, JSON index and 12 SQLite rows, package metadata except build time and local URL, 31 canonical mappings, 26 page targets and the validation summary for all 19 resources. It checks 342 ordered snapshot rows across six profiles, including ids, paths, cardinalities, slices, fixed values, patterns, type and profile restrictions, binding strength and ValueSet references.
- The QA checks compare errors, warnings and suppression counts. Both suppressed 24 warnings and three hints. Java also reports informational messages on the Common Languages binding, a deprecated extension and, for the uncorrected organization code, an unmatched open slice. Text, narrative, tooling extensions and the full contents of OperationOutcomes are outside the equality checks.

## US Core 6.1.0

[US Core comparison and benchmark](us-core.md) covers 393 R4 JSON inputs, 59 profiles and 3,074 snapshot elements. The runner checks both package indexes, differentials, selected snapshot fields, complete validation summaries, visible QA locations by severity, suppression counts and narrative coverage. It records differences in narrative status. This comparison uses a shared Jira artifact list and disabled site generation.

### Offline behavior

The resolver follows canonical references through version 1 and 2 package indexes, falling back to directory scans for unindexed packages. A selected extension definition takes precedence over the embedded R4 extension of the same canonical. Competing package definitions are rejected when referenced. Direct package coordinates still have to match exactly. With `pin-multiples`, the builder consults available indexes on dependency chains to qualify competing references. Supply definitions needed from transitive packages explicitly.

Missing terminology OIDs are errors for HL7 and FHIR guides and warnings otherwise. The check follows the [Publisher 3.0.12 OID rule](https://github.com/HL7/fhir-ig-publisher/blob/3.0.12/org.hl7.fhir.publisher.core/src/main/java/org/hl7/fhir/igtools/publisher/PublisherProcessor.java#L782-L795). Old dependency warnings use a three-month threshold and newer stable same-major R4 releases available in the build cache. Counts can change with the date and available packages.

The package validation summary records resource findings before suppression. Native QA keeps the suppressed findings under `suppressed`. Supported rules include selected Java messages with exact resource and array locations, narrative recommendations, example descriptions and terminology diagnostics. Suppressions never hide errors. Wildcard matching and the full Java ruleset remain unverified.

### Site generation

The [US Core site run](us-core-site.md) compares Maki with Java and Jekyll. Compatibility covers a pinned HL7 template chain, page inventories, profile anchors and download checks. The full-site QA reports differ.

### Java fixture caveat

The JSON fixtures omit the optional page tree. In a separate test with a toc.html root and index.html child, Publisher 3.0.12 with fhir2.base.template 1.1.1 and generation disabled stopped while writing `temp/pages/_includes/en/toc.xml`. The observed run wrote an exception in QA without producing a package. The US Core runner creates this empty directory while Java prepares its working tree.
