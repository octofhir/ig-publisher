use crate::Report;
use anyhow::{Context, Result, ensure};
use octofhir_fhirschema::{
    FhirVersion,
    validation::{ResourceJsonError, parse_resource_json},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub(crate) struct Resource {
    pub file: String,
    pub data: Value,
}

pub(crate) struct Project {
    pub guide: Value,
    pub report: Report,
    pub resources: BTreeMap<String, Resource>,
    pub declared: BTreeMap<String, Declaration>,
}

pub(crate) enum Declaration {
    Definition,
    Example(Option<String>),
}

fn ini(text: &str) -> Result<(String, String)> {
    let mut active = false;
    let mut map = BTreeMap::new();
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if line.starts_with('[') {
            active = line.eq_ignore_ascii_case("[IG]");
            continue;
        }
        if active {
            let (key, val) = line.split_once('=').context("expected key=value in [IG]")?;
            let key = key.trim().to_ascii_lowercase();
            if matches!(key.as_str(), "ig" | "template") {
                ensure!(
                    map.insert(key.clone(), val.trim().to_owned()).is_none(),
                    "duplicate [IG] {key}"
                );
            }
        }
    }
    let mut take = |k: &str| {
        map.remove(k)
            .filter(|s| !s.is_empty())
            .with_context(|| format!("missing [IG] {k}"))
    };
    Ok((take("ig")?, take("template")?))
}

fn local(root: &Path, relative: &str) -> Result<PathBuf> {
    let clean = relative.replace('\\', "/");
    let path = Path::new(&clean);
    ensure!(
        path.is_relative()
            && !path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir)),
        "path outside project: {relative}"
    );
    let path = root.join(path);
    // Missing generated inputs are allowed during discovery, but even their
    // nearest existing parent must belong to the project.
    let mut parent = path.as_path();
    while !parent.try_exists()? {
        parent = parent.parent().context("invalid input path")?;
    }
    ensure!(
        parent.canonicalize()?.starts_with(root),
        "path outside project: {relative}"
    );
    Ok(path)
}

pub(crate) fn read_json(path: &Path) -> Result<Value> {
    let src = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    parse_resource_json(src.trim_start_matches('\u{feff}'), FhirVersion::R4)
        .map_err(|e| match e {
            ResourceJsonError::Invalid(list) => anyhow::anyhow!("{}", list[0]),
            other => other.into(),
        })
        .with_context(|| format!("invalid JSON in {}", path.display()))
}

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value.as_str().into_iter().chain(
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str),
    )
}

fn dependencies(ig: &Value) -> Vec<String> {
    ig["dependsOn"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| {
            format!(
                "{}#{}",
                d["packageId"].as_str().or(d["uri"].as_str()).unwrap_or("?"),
                d["version"].as_str().unwrap_or("?")
            )
        })
        .collect()
}

impl Project {
    pub fn root(path: &Path) -> Result<PathBuf> {
        let path = path
            .canonicalize()
            .with_context(|| format!("opening {}", path.display()))?;
        let root = if path.is_dir() {
            path
        } else {
            ensure!(
                path.file_name().is_some_and(|n| n == "ig.ini"),
                "expected a project directory or ig.ini"
            );
            path.parent()
                .context("missing project directory")?
                .to_owned()
        };
        Ok(root)
    }
    pub fn load(path: &Path) -> Result<Self> {
        let root = Self::root(path)?;
        let (guide, template) =
            ini(&fs::read_to_string(local(&root, "ig.ini")?).context("reading ig.ini")?)?;
        let input = local(&root, &guide)?;
        let fsh = local(&root, "input/fsh")?.is_dir();
        let mut report = Report {
            guide: guide.clone(),
            template,
            package_id: None,
            fhir_version: None,
            dependencies: vec![],
            fsh,
            resources: 0,
            checked: 0,
            scope: "Input inventory only",
            issues: vec![],
        };
        let mut declared = BTreeMap::new();
        let mut resources = BTreeMap::new();
        if !input.is_file() {
            if fsh {
                for name in ["sushi-config.yaml", "sushi-config.yml"] {
                    let file = local(&root, name)?;
                    if !file.is_file() {
                        continue;
                    }
                    let config: Value = yaml_serde::from_str(&fs::read_to_string(file)?)
                        .context("reading SUSHI configuration")?;
                    report.package_id = config["id"].as_str().map(str::to_owned);
                    report.fhir_version = strings(&config["fhirVersion"]).next().map(str::to_owned);
                    if let Some(deps) = config["dependencies"].as_object() {
                        for (k, v) in deps {
                            report.dependencies.push(format!(
                                "{k}#{}",
                                v.as_str().or(v["version"].as_str()).unwrap_or("?")
                            ));
                        }
                    }
                    break;
                }
            }
            report.error(
                &guide,
                "missing-guide",
                if fsh {
                    "Generate FSH resources first. Native FSH compilation is not available yet."
                } else {
                    "ImplementationGuide file not found"
                },
            );
            return Ok(Self {
                guide: Value::Null,
                report,
                resources,
                declared,
            });
        }
        ensure!(
            input.extension().is_some_and(|x| x == "json"),
            "only JSON ImplementationGuide inputs are supported"
        );
        let input = input.canonicalize()?;
        let ig = read_json(&input)?;
        ensure!(
            ig["resourceType"] == "ImplementationGuide",
            "{guide} is not an ImplementationGuide"
        );
        report.package_id = ig["packageId"].as_str().map(str::to_owned);
        report.fhir_version = strings(&ig["fhirVersion"]).next().map(str::to_owned);
        report.dependencies = dependencies(&ig);
        if report.package_id.as_deref().is_none_or(str::is_empty) {
            report.error(&guide, "missing-package", "Missing packageId")
        }
        if strings(&ig["fhirVersion"]).collect::<Vec<_>>() != ["4.0.1"] {
            report.error(
                &guide,
                "unsupported-release",
                "Only FHIR 4.0.1 is supported",
            )
        }
        for r in ig["definition"]["resource"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let Some(key) = r["reference"]["reference"].as_str() else {
                report.error(
                    &guide,
                    "missing-reference",
                    "Expected definition.resource.reference.reference",
                );
                continue;
            };
            let declaration = if let Some(url) = r["exampleCanonical"].as_str() {
                Declaration::Example(Some(url.into()))
            } else if r["exampleBoolean"] == true {
                Declaration::Example(None)
            } else {
                Declaration::Definition
            };
            if declared.insert(key.to_owned(), declaration).is_some() {
                report.error(&guide, "duplicate-reference", key);
            }
        }
        let mut folders = BTreeSet::from([
            "input/resources".to_string(),
            "input/examples".to_string(),
            "input/profiles".to_string(),
            "input/extensions".to_string(),
            "input/vocabulary".to_string(),
        ]);
        if fsh || guide.replace('\\', "/").starts_with("fsh-generated/") {
            folders.insert("fsh-generated/resources".to_string());
        }
        for param in ig["definition"]["parameter"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if param["code"] == "path-resource" {
                let dir = param["value"]
                    .as_str()
                    .context("missing path-resource value")?;
                if !local(&root, dir)?.is_dir() {
                    report.error(&guide, "missing-path", dir)
                }
                folders.insert(dir.to_string());
            }
        }
        let mut paths = BTreeSet::new();
        for dir in folders {
            let folder = local(&root, &dir)?;
            if !folder.exists() {
                continue;
            }
            for entry in fs::read_dir(&folder)? {
                let path = entry?.path();
                let full = path.canonicalize()?;
                ensure!(
                    full.starts_with(&root),
                    "resource outside project: {}",
                    path.display()
                );
                if full == input {
                    continue;
                }
                if !full.is_file() || path.extension().is_some_and(|e| e == "xml" || e == "ttl") {
                    report.error(
                        &dir,
                        "unsupported-input",
                        format!(
                            "Cannot inspect {}",
                            path.file_name().unwrap().to_string_lossy()
                        ),
                    );
                } else if path.extension().is_some_and(|e| e == "json") {
                    paths.insert(full);
                }
            }
        }
        for file in paths {
            let name = file
                .strip_prefix(&root)?
                .to_string_lossy()
                .replace('\\', "/");
            let data = match read_json(&file) {
                Ok(data) => data,
                Err(e) => {
                    report.error(&name, "invalid-json", e.root_cause().to_string());
                    continue;
                }
            };
            let (Some(kind), Some(id)) = (data["resourceType"].as_str(), data["id"].as_str())
            else {
                report.error(&name, "missing-identity", "Expected resourceType and id");
                continue;
            };
            let key = format!("{kind}/{id}");
            if let Some(prior) = resources.insert(
                key.clone(),
                Resource {
                    file: name.clone(),
                    data,
                },
            ) {
                report.error(
                    &name,
                    "duplicate-resource",
                    format!("{key} also defined in {}", prior.file),
                );
            }
        }
        for key in declared.keys() {
            if !resources.contains_key(key) {
                report.error(&guide, "missing-resource", key)
            }
        }
        report.resources = resources.len();
        Ok(Self {
            guide: ig,
            report,
            resources,
            declared,
        })
    }
}
