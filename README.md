# OctoFHIR IG Publisher

`igpub` is a standalone Rust CLI for inspecting FHIR implementation guides and building R4 JSON packages and English development sites offline. It runs without a FHIR server, Java, Node, Ruby, or the OctoFHIR command suite.

**Development preview.** The R4 build writes a development package and QA. The offline, generation-disabled workflow has been compared with Java Publisher on the clinic fixtures, [SMART App Launch 2.2.0](docs/compatibility.md#smart-app-launch-220) and [US Core 6.1.0](docs/us-core.md). The [US Core site comparison](docs/us-core-links.md) checks 59 rendered profiles and full-site QA with one pinned HL7 template family. The [mCODE 4.0.0 comparison](docs/mcode.md) covers an additional 53 profiles and a local HL7 template overlay. The [0.0.3 comparison](docs/r4-003.md) checks snapshot fields, narrative links, reference slices and full-site QA on both guides. Link counts and suppressed messages still differ. Keep the HL7 Publisher for production QA and release publication.

## Download the standalone CLI

Get the archive for your CPU and operating system from [GitHub Releases](https://github.com/octofhir/ig-publisher/releases). Verify its SHA-256 against the published checksums before extracting it. Run `./igpub --version` on macOS or Linux, or `.\igpub.exe --version` on Windows. The macOS binaries are not notarized.

```sh
./igpub doctor /path/to/guide
./igpub build /path/to/guide --site --no-sushi --package-cache-folder "$HOME/.fhir/packages"
```

The binary uses a local unpacked FHIR package cache. Guide dependencies and HL7 templates are separate downloads. Use a trusted project with R4 JSON inputs. See the [site setup](docs/us-core-site.md) for the required packages.

## Try the clinic guide

Build with stable Rust. The first build needs access to the Rust crate registry and the pinned Maki and FHIRSchema Git revisions, or a populated Cargo cache.

```sh
cargo build --locked
cargo run --locked -- doctor fixtures/r4
cargo run --locked -- check fixtures/r4 --json
```

The last command should exit with status 1. Two of the four synthetic patients break the clinic profile. One lacks the birth date required by the parent profile. The other has a regional identifier but no required local identifier. Look for FS1011 and FS1009 in the report.

For a standalone installation from this checkout, run `cargo install --locked --path .`. Only the `igpub` binary is installed.

## Inspect your guide

```sh
igpub doctor path/to/ig.ini
igpub check path/to/guide
igpub check fixtures/consumer --package-dir /path/to/unpacked/package --json
```

- `doctor` reads the IG path and template from `ig.ini`, inventories JSON resources and declared dependencies, and reports missing references and duplicate identities. A missing FSH-generated IG triggers discovery of the SUSHI configuration without migrating it.
- `check` uses the embedded R4 4.0.1 model, FHIRSchema and FHIRPath. It selects JSON files in `input/examples`, examples declared by the IG and resources with `meta.profile`. It checks profile availability, base chains, target type and example constraints. The command reads existing files and never executes template scripts.
- Supply unpacked packages with repeated `--package-dir` options. Each directory contains a `package.json` and the package's definitions. Direct dependencies must match by name and version. Site and package builds also follow cached manifest dependencies to resolve inherited profiles. Explicit versions take precedence. Supply missing dependencies explicitly for standalone checks. Conflicting profile canonicals are rejected.
- Both commands accept a project directory or its `ig.ini`, defaulting to the current directory. They do not write to the project or fetch packages. Use `--json` for a structured report. Treat diagnostics as project data.

A completed check returns 0 when there are no reported errors and 1 for reported errors. Invalid arguments and failures to run a check return 2. An inventory error stops validation. Check the scope and the number of checked examples before using results in CI.

## Build a development package

Use a local FHIR cache. For the clinic example, the builder reads Patient and Identifier snapshots from `hl7.fhir.r4.core#4.0.1/package/` under the cache root. The default cache is `~/.fhir/packages`. Nothing is fetched or installed by `igpub`.

```sh
igpub build fixtures/r4 --package-cache-folder "$HOME/.fhir/packages" --json
igpub -ig fixtures/r4 -generation-off -no-sushi -tx n/a -no-network
```

Both commands write `output/package.tgz`, `package.manifest.json`, `qa.json`, `qa.txt` and `qa.html` inside the guide. The archive includes the IG, definitions, examples, JSON and SQLite indexes, canonical paths, validation counts and OperationOutcomes. Packages carry `notForPublication: true`. Set `SOURCE_DATE_EPOCH` to a Unix timestamp for repeatable builds.

Both builds generate missing XHTML narratives in memory before validation. Existing text is preserved. The renderer supports Bundle entries and the guide's `no-narrative` selectors. Its tables differ from Java's layout. A cached `input-cache/jiraspec.xml` enables a local check for obsolete Jira artifacts.

| Command | Clean QA | Completed with resource errors | Build or argument failure |
| --- | ---: | ---: | ---: |
| `igpub build` | 0 | 1 | 2 |
| `igpub -ig PROJECT -generation-off` | 0 | 0 | 2 |

The clinic producer intentionally has two invalid examples. In Java compatibility mode, inspect `qa.json` before accepting a build. The observed `-no-errors` behavior for these resource errors also returns 0. For strict error gating use `igpub build`.

- Supply explicit dependencies as `--package-dir DIR` or cache them under `name#version/package`. The Java-style cache option is `-package-cache-folder DIR`. Only `-tx n/a` is supported.
- The build uses existing JSON, including pre-generated FSH resources with `--no-sushi`. It never executes project scripts. Refresh generated inputs before building.
- Use a clean project copy for each publisher. Builds lock their output, stage new files and publish `qa.json` last. A failed build after acquiring managed output replaces old results with an exception report. Conflicting unmanaged output and concurrent writers are refused. Always check process status before reading QA.

## Render an HL7 development site

Use a trusted R4 guide and unpacked packages from the [US Core site setup](docs/us-core-site.md). Both commands enable Maki. Run either on a clean copy.

```sh
igpub build path/to/guide --site --no-sushi
igpub -ig path/to/guide -no-sushi -tx n/a -no-network
```

Open `output/en/index.html` or serve `output/` locally. The site includes profile views, offline ValueSet expansions, a local link audit, downloads and `full-ig.zip`. The `errs` field in `qa.json` excludes `broken-links`. Both contribute to strict build failure. The Java-style command returns 0 for a completed build with QA errors. Check `qa.json` or use `build --site` for strict exit codes. Omit `--site` from `build` or pass `-generation-off` with `-ig` to skip the site. A new build removes files listed in the previous site manifest.

## Scope

Only flat R4 JSON resource directories are supported. Snapshot tests cover inherited cardinalities, identifier and backbone slices, choice restrictions and typed Bundle entries. The build reads selected location-specific suppressions from `input/ignoreWarnings.txt` and records them in `qa.json`. Other differential patterns and suppression formats need independent verification. Site generation supports selected Liquid and Markdown constructs and local English links. Native FSH compilation, Ant tasks, Jekyll plugins and remote terminology remain outside this build. See the [Java interoperability test and known differences](docs/compatibility.md) and the [HL7 reference project](https://github.com/HL7/fhir-ig-publisher).
