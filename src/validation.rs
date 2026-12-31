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
    project: &Project,
    cache: Option<&Path>,
) -> Result<Vec<Resource>> {
    let required = &project.report.dependencies;
    let extensions = "hl7.fhir.uv.extensions.r4#5.4.1".to_owned();
    let mut indexed = BTreeMap::<String, Vec<(PathBuf, String)>>::new();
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
                queue.push_back((cache.join(dep).join("package"), Some(dep.clone())));
            }
        }
        let directory = cache.join(&extensions).join("package");
        if directory.is_dir()
            && project.guide["packageId"] != "hl7.fhir.uv.extensions.r4"
            && !required
                .iter()
                .any(|d| d.starts_with("hl7.fhir.uv.extensions.r4#"))
        {
            queue.push_back((directory, Some(extensions.clone())));
        }
    }
    let mut selected = BTreeSet::new();
    while let Some((dir, expected)) = queue.pop_front() {
        if expected.as_ref().is_some_and(|dep| loaded.contains(dep)) {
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
        if let Some(ref dep) = expected {
            ensure!(dep == &id, "cache entry {dep} contains {id}");
        }
        ensure!(loaded.insert(id.clone()), "duplicate dependency {id}");
        if let Some(versions) = manifest["fhirVersions"].as_array() {
            ensure!(
                versions.iter().any(|v| v == "4.0.1"),
                "{id} does not declare FHIR R4 4.0.1"
            );
        }
        // Breadth first. Explicit package directories and all direct dependencies
        // precede transitives. Never fetch packages while following manifests.
        let name = manifest["name"].as_str().unwrap();
        let transitive = expected.is_some() && !required.contains(&id) && id != extensions;
        // Example packages may contain copies of core conformance resources.
        if transitive && manifest["type"] == "fhir.examples" {
            continue;
        }
        if !selected.insert(name.to_owned()) && transitive {
            continue;
        }
        if let (Some(cache), Some(deps)) = (cache, manifest["dependencies"].as_object()) {
            for (name, version) in deps {
                let Some(version) = version.as_str() else {
                    continue;
                };
                if selected.contains(name)
                    || name == "hl7.fhir.r4.core"
                    || !crate::package::token(name)
                    || !crate::package::token(version)
                    || matches!(version, "current" | "dev" | "latest")
                {
                    continue;
                }
                let dep = format!("{name}#{version}");
                let path = cache.join(&dep).join("package");
                if path.join("package.json").is_file() {
                    queue.push_back((path, Some(dep)))
                }
            }
        }
        // Most package resources are unrelated to the guide. Read a v2 index
        // first, then follow canonical references across reachable packages.
        let index_path = dir.join(".index.json");
        if index_path.try_exists()? {
            ensure!(
                index_path.canonicalize()?.starts_with(&dir),
                "index escapes package {id}"
            );
            let index = read_json(&index_path)?;
            if index["index-version"] == 2 || index["index-version"] == 1 {
                for row in index["files"].as_array().context("invalid package index")? {
                    if !matches!(
                        row["resourceType"].as_str(),
                        Some("StructureDefinition" | "ValueSet" | "CodeSystem")
                    ) {
                        continue;
                    }
                    let url = row["url"].as_str().context("missing indexed canonical")?;
                    // Only import inherited schemas from transitives. The terminology
                    // catalog resolves system versions independently of the profile graph.
                    if transitive
                        && (row["resourceType"] != "StructureDefinition"
                            || indexed.contains_key(url)
                            || defs.iter().any(|r: &Resource| r.data["url"] == url))
                    {
                        continue;
                    }
                    if id == extensions
                        && !required.contains(&id)
                        && (row["type"] != "Extension"
                            || indexed.contains_key(url)
                            || defs.iter().any(|r: &Resource| r.data["url"] == url))
                    {
                        continue;
                    }
                    let name = row["filename"].as_str().context("missing index filename")?;
                    ensure!(
                        name.ends_with(".json") && !name.contains(['/', '\\', ':']),
                        "unsafe index filename {name}"
                    );
                    indexed
                        .entry(url.into())
                        .or_default()
                        .push((dir.clone(), format!("{id}/{name}")));
                }
                continue;
            }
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
                if transitive
                    && (data["resourceType"] != "StructureDefinition"
                        || indexed.contains_key(data["url"].as_str().unwrap_or_default())
                        || defs.iter().any(|r| r.data["url"] == data["url"]))
                {
                    continue;
                }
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
    let mut pending = BTreeSet::new();
    for value in std::iter::once(&project.guide)
        .chain(project.resources.values().chain(&defs).map(|r| &r.data))
    {
        collect_canonicals(value, &mut pending);
    }
    while let Some(url) = pending.pop_first() {
        for (dir, file) in indexed.remove(&url).unwrap_or_default() {
            let (_, name) = file.rsplit_once('/').context("invalid file path")?;
            let path = dir
                .join(name)
                .canonicalize()
                .with_context(|| format!("opening {file}"))?;
            ensure!(path.starts_with(&dir), "file escapes package: {file}");
            let data = read_json(&path)?;
            ensure!(data["url"] == url, "stale index for {file}");
            collect_canonicals(&data, &mut pending);
            defs.push(Resource { file, data });
        }
    }
    Ok(defs)
}

fn collect_canonicals(v: &Value, refs: &mut BTreeSet<String>) {
    match v {
        Value::String(s) if s.contains(':') => {
            refs.insert(s.split(['|', '#']).next().unwrap_or_default().to_owned());
        }
        Value::Array(items) => {
            for item in items {
                collect_canonicals(item, refs)
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                collect_canonicals(item, refs)
            }
        }
        _ => {}
    }
}

// Most definitions are large and never referenced as instances. Copy only
// the exact local targets that can participate in a resolve() discriminator.
fn slice_targets(
    resources: &BTreeMap<String, Resource>,
) -> std::collections::HashMap<String, Arc<Value>> {
    fn collect<'a>(value: &'a Value, keys: &mut BTreeSet<&'a str>) {
        match value {
            Value::Object(map) => {
                if let Some(reference) = map.get("reference").and_then(Value::as_str) {
                    keys.insert(reference);
                }
                for child in map.values() {
                    collect(child, keys)
                }
            }
            Value::Array(items) => {
                for child in items {
                    collect(child, keys)
                }
            }
            _ => {}
        }
    }
    let mut keys = BTreeSet::new();
    for resource in resources.values() {
        collect(&resource.data, &mut keys);
    }
    keys.into_iter()
        .filter_map(|key| {
            resources
                .get(key)
                .map(|r| (key.to_owned(), Arc::new(r.data.clone())))
        })
        .collect()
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
    let mut embedded_extensions = BTreeSet::new();
    for (name, schema) in &schemas {
        if schema.type_name == "Extension"
            && schema.url != "http://hl7.org/fhir/StructureDefinition/Extension"
        {
            embedded_extensions.insert(schema.url.clone());
        }
        let shared = Arc::new(schema.clone());
        for key in [
            name.clone(),
            schema.url.clone(),
            format!("{}|4.0.1", schema.url),
        ] {
            provider.add_schema(key.clone(), shared.clone());
            types.insert(key, schema.type_name.clone());
        }
    }
    let mut interfaces = octofhir_fhirschema::StructureInterfaces::default();
    let mut terms = LocalTerminology::default();
    for (n, resource) in deps.iter().chain(project.resources.values()).enumerate() {
        let r = &resource.data;
        let kind = r["resourceType"].as_str().unwrap_or_default();
        if matches!(kind, "CodeSystem" | "ValueSet") {
            terms.register(r);
        }
        if kind != "StructureDefinition" {
            continue;
        }
        interfaces.register(r);
        let file = &resource.file;
        let url = r["url"]
            .as_str()
            .with_context(|| format!("{file}: missing url"))?;
        ensure!(
            url.contains(':') && !url.contains('|'),
            "{file}: invalid canonical {url}"
        );
        let packaged_extension = n < deps.len()
            && r["type"] == "Extension"
            && r["derivation"] == "constraint"
            && embedded_extensions.contains(url);
        ensure!(
            !provider.has_schema(url) || (packaged_extension && !bases.contains_key(url)),
            "{file}: ambiguous profile {url}"
        );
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
    let engine = Arc::new(engine);
    let validator = FhirValidator::new_with_fhirpath(Arc::new(provider), engine.clone())
        .with_slice_targets(slice_targets(&project.resources))
        .with_structure_interfaces(interfaces)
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
        if all {
            for name in &names {
                let Some(profile) = project.resources.values().find(|r| {
                    r.data["resourceType"] == "StructureDefinition" && r.data["url"] == *name
                }) else {
                    continue;
                };
                let Some(root) = profile
                    .data
                    .pointer("/differential/element/0")
                    .filter(|e| e["path"] == kind)
                else {
                    continue;
                };
                for rule in root["constraint"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|c| c["severity"] == "warning")
                {
                    let (Some(expr), Some(key)) =
                        (rule["expression"].as_str(), rule["key"].as_str())
                    else {
                        continue;
                    };
                    if let Ok(context) = engine
                        .prepare_context(Arc::new(data.clone()), Some(kind), &Default::default())
                        .await
                        && let Ok(result) = engine.evaluate(expr, &context).await
                        && !result.is_constraint_satisfied()
                    {
                        project.report.issues.push(Issue {
                            file: file.clone(),
                            severity: "warning",
                            path: kind.into(),
                            code: key.into(),
                            message: format!("{} ({expr})", rule["human"].as_str().unwrap_or(key)),
                        });
                    }
                }
            }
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
    crate::qa::group_errors(&mut project.report.issues);
    if !all && project.report.checked == 0 && project.report.error_count() == 0 {
        bail!("no JSON examples found to check");
    }
    Ok(())
}

/// Offline publication checks, independent of per-instance validation.
pub(crate) fn publication_checks(project: &mut Project) {
    let mut examples = BTreeSet::new();
    let mut indirect = BTreeSet::new();
    for (key, res) in &project.resources {
        let declared = match project.declared.get(key) {
            Some(Declaration::Example(url)) => url.as_deref(),
            _ if res.file.contains("/examples/") => None,
            _ => continue,
        };
        if let Ok(keys) = profile_keys(&res.data, declared) {
            indirect.extend(
                crate::qa::bundle_profiles(project, &res.data, &keys)
                    .into_iter()
                    .map(str::to_owned),
            );
            for entry in res.data["entry"].as_array().into_iter().flatten() {
                if let Ok(child) = profile_keys(&entry["resource"], None) {
                    indirect.extend(child.into_iter().map(str::to_owned));
                }
            }
            examples.extend(keys.into_iter().map(str::to_owned));
        }
    }
    for (key, res) in &project.resources {
        let data = &res.data;
        if matches!(project.declared.get(key), Some(Declaration::Example(_)))
            || res.file.contains("/examples/")
            || data["resourceType"] != "StructureDefinition"
            || data["kind"] != "resource"
            || data["derivation"] != "constraint"
            || data["abstract"] != false
        {
            continue;
        }
        let Some(url) = data["url"].as_str() else {
            continue;
        };
        let included = |urls: &BTreeSet<String>| {
            urls.contains(url)
                || data["version"]
                    .as_str()
                    .is_some_and(|v| urls.contains(&format!("{url}|{v}")))
        };
        if !included(&examples) {
            let (severity, code, message) = if included(&indirect) {
                (
                    "information",
                    "indirect-example",
                    "Examples occur in a Bundle without a direct link to this profile.",
                )
            } else {
                (
                    "warning",
                    "no-profile-example",
                    "No example declares this profile.",
                )
            };
            project.report.issues.push(Issue {
                file: res.file.clone(),
                severity,
                code: code.into(),
                path: format!("StructureDefinition.where(url = '{url}')"),
                message: message.into(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn resolve_only_exact_local_references() {
        let make = |data| Resource {
            file: "example.json".into(),
            data,
        };
        let resources = BTreeMap::from([
            (
                "DiagnosticReport/r".into(),
                make(
                    json!({"result":[{"reference":"Observation/a"},{"reference":"https://example.org/Observation/b"},{"reference":"#b"}]}),
                ),
            ),
            (
                "Observation/a".into(),
                make(json!({"resourceType":"Observation","id":"a"})),
            ),
            (
                "Observation/b".into(),
                make(json!({"resourceType":"Observation","id":"b"})),
            ),
        ]);
        let targets = slice_targets(&resources);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets["Observation/a"]["id"], "a");
    }

    #[test]
    fn cached_bases_follow_cycles_once_and_respect_direct_versions() {
        let tmp = tempfile::tempdir().unwrap();
        let mut project = Project::load(Path::new("fixtures/r4")).unwrap();
        project.report.dependencies = vec!["test.child#1".into(), "test.explicit#2".into()];
        for (name, version, deps) in [
            (
                "test.child",
                "1",
                json!({"test.explicit":"1","test.parent":"1"}),
            ),
            ("test.explicit", "1", json!({})),
            ("test.explicit", "2", json!({})),
            ("test.parent", "1", json!({"test.child":"1"})),
        ] {
            let folder = tmp.path().join(format!("{name}#{version}/package"));
            fs::create_dir_all(&folder).unwrap();
            fs::write(
                folder.join("package.json"),
                json!({"name":name,"version":version,"dependencies":deps}).to_string(),
            )
            .unwrap();
            fs::write(folder.join("profile.json"),json!({"resourceType":"StructureDefinition","url":format!("urn:{name}"),"version":version}).to_string()).unwrap();
        }
        let result = load_dependencies(&[], &project, Some(tmp.path())).unwrap();
        assert_eq!(result.len(), 3);
        assert!(result.iter().any(|r| r.file.starts_with("test.parent#1/")));
        assert!(
            !result
                .iter()
                .any(|r| r.file.starts_with("test.explicit#1/"))
        );
    }
}
