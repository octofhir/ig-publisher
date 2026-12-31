use crate::{
    Issue,
    project::{Declaration, Project, Resource, read_json},
};
use anyhow::{Context, Result, bail, ensure};
use octofhir_fhirpath::{FhirPathEngine, evaluator::create_function_registry};
use octofhir_fhirschema::{
    FhirSchemaModelProvider, FhirValidator, FhirVersion, InMemorySchemaProvider, LocalTerminology,
    ModelFhirVersion, get_schemas, translate,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) fn load_dependencies(
    dirs: &[PathBuf],
    required: &[String],
    cache: Option<&Path>,
) -> Result<Vec<Resource>> {
    let mut loaded = BTreeSet::new();
    let mut defs = vec![];
    // Prefer explicitly supplied packages, then fill missing exact versions from the build cache.
    let mut queue: std::collections::VecDeque<_> =
        dirs.iter().cloned().map(|dir| (dir, None)).collect();
    if let Some(cache) = cache {
        for dep in required {
            let (name, version) = dep.split_once('#').context("invalid dependency")?;
            ensure!(
                crate::package::token(name) && crate::package::token(version),
                "expected exact packageId and version for {dep}"
            );
            if dep != "hl7.fhir.r4.core#4.0.1" {
                queue.push_back((cache.join(dep).join("package"), Some(dep)));
            }
        }
    }
    for (dir, expected) in queue {
        if expected.is_some_and(|dep| loaded.contains(dep)) {
            continue;
        }
        let dir = dir
            .canonicalize()
            .with_context(|| format!("opening {}", dir.display()))?;
        let manifest_path = dir
            .join("package.json")
            .canonicalize()
            .context("locating dependency package.json")?;
        ensure!(
            manifest_path.starts_with(&dir),
            "manifest escapes package directory"
        );
        let manifest = read_json(&manifest_path)?;
        let id = format!(
            "{}#{}",
            manifest["name"].as_str().context("missing package name")?,
            manifest["version"]
                .as_str()
                .context("missing package version")?
        );
        if let Some(dep) = expected {
            ensure!(*dep == id, "cache entry {dep} contains {id}");
        }
        ensure!(loaded.insert(id.clone()), "duplicate dependency {id}");
        if let Some(versions) = manifest["fhirVersions"].as_array() {
            ensure!(
                versions.iter().any(|v| v == "4.0.1"),
                "{id} does not declare FHIR R4 4.0.1"
            );
        }
        let mut paths = fs::read_dir(&dir)?
            .map(|entry| entry.map(|e| e.path()))
            .collect::<std::io::Result<Vec<_>>>()?;
        paths.sort();
        for path in paths {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.ends_with(".json") || name.starts_with('.') || name == "package.json" {
                continue;
            }
            ensure!(
                path.canonicalize()?.starts_with(&dir),
                "file escapes package {id}"
            );
            let data = read_json(&path)?;
            if matches!(
                data["resourceType"].as_str(),
                Some("StructureDefinition" | "ValueSet" | "CodeSystem")
            ) {
                defs.push(Resource {
                    file: format!("{id}/{name}"),
                    data,
                });
            }
        }
    }
    let missing: Vec<_> = required
        .iter()
        .filter(|d| d.as_str() != "hl7.fhir.r4.core#4.0.1" && !loaded.contains(*d))
        .cloned()
        .collect();
    ensure!(
        missing.is_empty(),
        "supply --package-dir for {}",
        missing.join(", ")
    );
    Ok(defs)
}

fn profile_keys<'a>(resource: &'a Value, declared: Option<&'a str>) -> Result<BTreeSet<&'a str>> {
    let mut urls = BTreeSet::new();
    if let Some(value) = resource.pointer("/meta/profile") {
        for url in value.as_array().context("meta.profile must be an array")? {
            urls.insert(url.as_str().context("meta.profile must contain strings")?);
        }
    }
    urls.extend(declared);
    Ok(urls)
}

pub(crate) async fn run(project: &mut Project, deps: &[Resource], all: bool) -> Result<()> {
    let mut schemas = get_schemas(FhirVersion::R4).clone();
    let mut provider = InMemorySchemaProvider::new();
    let mut types = BTreeMap::new();
    let mut bases = BTreeMap::new();
    for (name, schema) in &schemas {
        let shared = Arc::new(schema.clone());
        for key in [
            name.clone(),
            schema.url.clone(),
            format!("{}|4.0.1", schema.url),
        ] {
            provider.add_schema(key.clone(), shared.clone());
            types.insert(key, name.clone());
        }
    }
    let mut terms = LocalTerminology::default();
    for resource in deps.iter().chain(project.resources.values()) {
        let r = &resource.data;
        let kind = r["resourceType"].as_str().unwrap_or_default();
        if matches!(kind, "CodeSystem" | "ValueSet") {
            terms.register(r);
        }
        if kind != "StructureDefinition" {
            continue;
        }
        let file = &resource.file;
        let url = r["url"]
            .as_str()
            .with_context(|| format!("{file}: missing url"))?;
        ensure!(
            url.contains(':') && !url.contains('|'),
            "{file}: invalid canonical {url}"
        );
        ensure!(!provider.has_schema(url), "{file}: ambiguous profile {url}");
        let target = r["type"]
            .as_str()
            .with_context(|| format!("{file}: missing type"))?;
        if let Some(v) = r["fhirVersion"].as_str() {
            ensure!(v == "4.0.1", "{file}: incompatible release {v}");
        }
        let base = r["baseDefinition"]
            .as_str()
            .with_context(|| format!("{file}: missing baseDefinition"))?;
        let sd =
            serde_json::from_value(r.clone()).with_context(|| format!("reading profile {file}"))?;
        let schema = translate(sd, None).map_err(|e| anyhow::anyhow!("{file}: {e}"))?;
        let shared = Arc::new(schema.clone());
        let versioned = r["version"].as_str().map(|v| format!("{url}|{v}"));
        for key in std::iter::once(url.to_owned()).chain(versioned) {
            provider.add_schema(key.clone(), shared.clone());
            types.insert(key.clone(), target.to_owned());
            bases.insert(key.clone(), base.to_owned());
            schemas.insert(key, schema.clone());
        }
    }
    for start in bases.keys() {
        let mut key = start;
        let mut seen = BTreeSet::new();
        while let Some(base) = bases.get(key) {
            ensure!(seen.insert(key), "cyclic baseDefinition for {start}");
            ensure!(
                provider.has_schema(base),
                "{key}: missing baseDefinition {base}"
            );
            key = base;
        }
    }
    let model = Arc::new(FhirSchemaModelProvider::new(schemas, ModelFhirVersion::R4));
    let engine = FhirPathEngine::new(Arc::new(create_function_registry()), model)
        .await
        .map_err(|e| anyhow::anyhow!("FHIRPath: {e}"))?;
    let validator = FhirValidator::new_with_fhirpath(Arc::new(provider), Arc::new(engine))
        .with_core_release(FhirVersion::R4)
        .with_core_codings(FhirVersion::R4, false)
        .with_local_terminology(Arc::new(terms));
    let inputs = project
        .resources
        .iter()
        .map(|(key, r)| (project.declared.get(key), &r.file, &r.data));
    let guide_file = project.report.guide.clone();
    let guide = all.then_some((None, &guide_file, &project.guide));
    for (declaration, file, data) in inputs.chain(guide) {
        let kind = data["resourceType"]
            .as_str()
            .context("missing resourceType")?;

        let declared = match declaration {
            Some(Declaration::Example(url)) => url.as_deref(),
            _ => None,
        };
        if !all
            && !file.contains("/examples/")
            && !matches!(declaration, Some(Declaration::Example(_)))
            && data.pointer("/meta/profile").is_none()
        {
            continue;
        }
        let mut names = vec![];
        for url in profile_keys(data, declared).with_context(|| file.clone())? {
            match types.get(url) {
                Some(t) if t == kind => names.push(url.to_owned()),
                Some(t) => project.report.error(
                    file,
                    "profile-type",
                    format!("{url} constrains {t}, received {kind}"),
                ),
                None => project.report.error(file, "missing-profile", url),
            }
        }
        if names.is_empty() {
            if !types.contains_key(kind) {
                project.report.error(file, "unknown-type", kind);
                continue;
            }
            names.push(kind.to_owned());
        }
        let result = validator.validate(data, names).await;
        project.report.checked += 1;
        for (severity, items) in [("error", result.errors), ("warning", result.warnings)] {
            for e in items {
                project.report.issues.push(Issue {
                    file: file.clone(),
                    severity,
                    code: e.error_type,
                    path: e
                        .path
                        .iter()
                        .map(|v| {
                            v.as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| v.to_string())
                        })
                        .collect::<Vec<_>>()
                        .join("."),
                    message: e.message.unwrap_or_default(),
                });
            }
        }
    }
    if !all && project.report.checked == 0 && project.report.error_count() == 0 {
        bail!("no JSON examples found to check");
    }
    Ok(())
}

/// Offline publication checks, independent of per-instance validation.
pub(crate) fn publication_checks(project: &mut Project) {
    let mut examples = BTreeSet::new();
    for (key, res) in &project.resources {
        let declared = match project.declared.get(key) {
            Some(Declaration::Example(url)) => url.as_deref(),
            _ if res.file.contains("/examples/") => None,
            _ => continue,
        };
        if let Ok(keys) = profile_keys(&res.data, declared) {
            examples.extend(keys);
        }
    }
    for (key, res) in &project.resources {
        if matches!(project.declared.get(key), Some(Declaration::Example(_)))
            || res.file.contains("/examples/")
        {
            continue;
        }
        let data = &res.data;
        let mut warn = |code: &str, path: &str, message: &str| {
            project.report.issues.push(Issue {
                file: res.file.clone(),
                severity: "warning",
                code: code.into(),
                path: path.into(),
                message: message.into(),
            })
        };
        match data["resourceType"].as_str() {
            Some("CodeSystem" | "ValueSet") => {
                let has_oid = data["identifier"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|v| {
                        v["system"] == "urn:ietf:rfc:3986"
                            && v["value"]
                                .as_str()
                                .is_some_and(|s| s.starts_with("urn:oid:"))
                    });
                if !has_oid {
                    warn(
                        "missing-oid",
                        "identifier",
                        "Consider an OID for use in systems that identify terminology by OID.",
                    );
                }
            }
            Some("StructureDefinition")
                if data["kind"] == "resource"
                    && data["derivation"] == "constraint"
                    && data["abstract"] == false =>
            {
                if let Some(url) = data["url"].as_str()
                    && !examples.contains(url)
                    && !data["version"]
                        .as_str()
                        .is_some_and(|v| examples.contains(format!("{url}|{v}").as_str()))
                {
                    warn(
                        "no-profile-example",
                        "url",
                        "No example directly declares this profile.",
                    );
                }
            }
            _ => {}
        }
    }
}
