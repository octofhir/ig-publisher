# OctoFHIR IG Publisher

`igpub` is a standalone Rust CLI for inspecting FHIR implementation guides and checking R4 JSON examples offline. It runs without a FHIR server, Java, Node, Ruby, or the OctoFHIR command suite.

**Development preview.** The current milestone covers input discovery and example validation. Keep the HL7 Publisher for building packages, rendering sites and publishing releases. Java-style build commands are intentionally rejected until their outputs are supported.

## Try the clinic guide

Build with stable Rust. The first build needs access to the Rust crate registry or a populated Cargo cache.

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
- Supply unpacked packages with repeated `--package-dir` options. Each directory contains a `package.json` and the package's definitions. Direct dependencies must match by name and version. Supply required transitive definitions explicitly. Conflicting profile canonicals are rejected.
- Both commands accept a project directory or its `ig.ini`, defaulting to the current directory. They do not write to the project or fetch packages. Use `--json` for a structured report. Treat diagnostics as project data.

A completed check returns 0 when there are no reported errors and 1 for reported errors. Invalid arguments and failures to run a check return 2. An inventory error stops validation. Check the scope and the number of checked examples before using results in CI.

## Scope

This is an independent implementation. A passing check covers the selected examples only. The CLI does not compile FSH, generate snapshots, validate every conformance artifact, run remote terminology checks or produce publication QA. Only flat JSON resource directories are supported. Generated inputs must be refreshed by the author.

See [compatibility milestones](docs/compatibility.md) and the [HL7 reference project](https://github.com/HL7/fhir-ig-publisher).
