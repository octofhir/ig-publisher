//! Version references in snapshots without changing project inputs or selecting
//! unrelated versions just because they happen to be installed in the cache.
use crate::{
    Issue,
    package::token,
    project::{Project, Resource, read_json},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

const CORE: &str = "hl7.fhir.r4.core#4.0.1";

pub fn pins(
    project: &Project,
    deps: &[Resource],
    cache: &Path,
) -> Result<BTreeMap<String, String>> {
    let multiples = project
        .guide
        .pointer("/definition/parameter")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|p| p["code"] == "pin-canonicals" && p["value"] == "pin-multiples");
    let selected = deps
        .iter()
        .filter_map(|r| Some((r.data["url"].as_str()?, r.data["version"].as_str()?)))
        .collect::<BTreeMap<_, _>>();
    let mut queue = if multiples {
        project.report.dependencies.clone()
    } else {
        vec![]
    };
    queue.push(CORE.into());
    let mut visited = BTreeSet::new();
    let mut pins = BTreeMap::new();
    while let Some(id) = queue.pop() {
        if !visited.insert(id.clone()) {
            continue;
        }
        let Some((name, version)) = id.split_once('#') else {
            continue;
        };
        if !token(name) || !token(version) {
            continue;
        }
        let path = cache.join(&id).join("package");
        if !path.is_dir() {
            continue;
        }
        let dir = path.canonicalize()?;
        let manifest = dir.join("package.json");
        if !manifest.is_file() || !manifest.canonicalize()?.starts_with(&dir) {
            continue;
        }
        let package = read_json(&manifest)?;
        if package["name"] != name || package["version"] != version {
            continue;
        }
        if multiples && let Some(dependencies) = package["dependencies"].as_object() {
            for (name, version) in dependencies {
                if let Some(v) = version.as_str() {
                    queue.push(format!("{name}#{v}"));
                }
            }
        }
        let index = dir.join(".index.json");
        if !index.is_file() || !index.canonicalize()?.starts_with(&dir) {
            continue;
        }
        let index = read_json(&index)?;
        for row in index["files"].as_array().into_iter().flatten() {
            let (Some(url), Some(v)) = (row["url"].as_str(), row["version"].as_str()) else {
                continue;
            };
            if id == CORE && url.starts_with("http://hl7.org/fhir/") && !selected.contains_key(url)
            {
                pins.insert(url.to_owned(), v.to_owned());
            } else if multiples
                && let Some(&chosen) = selected.get(url)
                && chosen != v
            {
                pins.insert(url.to_owned(), chosen.to_owned());
            }
        }
    }
    Ok(pins)
}

fn pin(value: &mut Value, versions: &BTreeMap<String, String>) -> bool {
    let Some(url) = value.as_str() else {
        return false;
    };
    let Some(version) = versions.get(url) else {
        return false;
    };
    *value = json!(format!("{url}|{version}"));
    true
}

// The reference R4 model qualifies core definitions before applying local
// differentials. Authored references are only pinned on request.
pub fn pin_core(sd: &mut Value, versions: &BTreeMap<String, String>) {
    let base = sd["url"].as_str().unwrap_or_default().to_owned();
    for part in ["snapshot", "differential"] {
        for row in sd
            .pointer_mut(&format!("/{part}/element"))
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(fragment) = row["contentReference"]
                .as_str()
                .filter(|s| s.starts_with('#'))
            {
                row["contentReference"] = json!(format!("{base}{fragment}"));
            }
            if let Some(v) = row.pointer_mut("/binding/valueSet") {
                pin(v, versions);
            }
            for ty in row
                .get_mut("type")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                for field in ["profile", "targetProfile"] {
                    for v in ty
                        .get_mut(field)
                        .and_then(Value::as_array_mut)
                        .into_iter()
                        .flatten()
                    {
                        pin(v, versions);
                    }
                }
            }
        }
    }
}

pub fn apply(p: &mut Project, versions: &BTreeMap<String, String>) -> Result<()> {
    if !p
        .resources
        .values()
        .any(|r| r.data["resourceType"] == "StructureDefinition")
    {
        return Ok(());
    }
    let pin_authored = p
        .guide
        .pointer("/definition/parameter")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|p| {
            p["code"] == "pin-canonicals"
                && matches!(p["value"].as_str(), Some("pin-multiples" | "pin-all"))
        });
    for r in p.resources.values_mut() {
        if r.data["resourceType"] != "StructureDefinition" {
            continue;
        }
        for part in ["snapshot", "differential"] {
            let Some(rows) = r
                .data
                .pointer_mut(&format!("/{part}/element"))
                .and_then(Value::as_array_mut)
            else {
                continue;
            };
            for (pos, row) in rows.iter_mut().enumerate() {
                if row
                    .pointer("/base/path")
                    .is_some_and(|v| v == "Resource.id")
                    && let Some(ext) = row
                        .pointer_mut("/type/0/extension")
                        .and_then(Value::as_array_mut)
                {
                    for e in ext {
                        if e["url"]
                            == "http://hl7.org/fhir/StructureDefinition/structuredefinition-fhir-type"
                        {
                            e["valueUrl"] = json!("id");
                        }
                    }
                }
                if !pin_authored {
                    continue;
                }
                if let Some(v) = row.pointer_mut("/binding/valueSet") {
                    pin(v, versions);
                }
                let Some(types) = row.get_mut("type").and_then(Value::as_array_mut) else {
                    continue;
                };
                for (t, ty) in types.iter_mut().enumerate() {
                    for field in ["profile", "targetProfile"] {
                        let Some(urls) = ty.get_mut(field).and_then(Value::as_array_mut) else {
                            continue;
                        };
                        for (i, v) in urls.iter_mut().enumerate() {
                            if pin(v, versions) && field == "profile" {
                                let path = format!(
                                    "StructureDefinition.{part}.element[{pos}].type[{t}].{field}[{i}]"
                                );
                                p.report.issues.push(Issue {
                                    file: r.file.clone(),
                                    severity: "information",
                                    code: "pinned-profile".into(),
                                    path,
                                    message: format!("Pinned profile to {v}"),
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}
