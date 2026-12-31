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
