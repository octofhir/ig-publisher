//! Expand R4 constraint differentials by element id (paths are shared by slices).
use crate::project::{Project, Resource, read_json};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

const CORE: &str = "http://hl7.org/fhir/StructureDefinition/";

struct Catalog<'a> {
    core: &'a Path,
    profiles: BTreeMap<String, Value>,
    expanded: BTreeMap<String, Vec<Value>>,
    active: BTreeSet<String>,
}

pub fn expand(project: &mut Project, deps: &[Resource], cache: &Path) -> Result<()> {
    let core = cache.join("hl7.fhir.r4.core#4.0.1/package");
    let mut catalog = Catalog {
        core: &core,
        profiles: BTreeMap::new(),
        expanded: BTreeMap::new(),
        active: BTreeSet::new(),
    };
    for resource in deps.iter().chain(project.resources.values()) {
        let sd = &resource.data;
        if sd["resourceType"] != "StructureDefinition" {
            continue;
        }
        let url = sd["url"].as_str().context("missing profile url")?;
        ensure!(
            catalog.profiles.insert(url.into(), sd.clone()).is_none(),
            "duplicate profile {url}"
        );
    }
    for resource in project.resources.values_mut() {
        let sd = &mut resource.data;
        if sd["resourceType"] != "StructureDefinition" {
            continue;
        }
        let url = sd["url"].as_str().context("missing profile url")?;
        let elements = catalog
            .resolve(url, sd["type"].as_str().context("missing profile type")?)
            .with_context(|| format!("expanding {url}"))?;
        sd["snapshot"] = json!({"element":elements});
    }
    Ok(())
}

fn id(element: &Value) -> Result<&str> {
    element["id"].as_str().context("missing element id")
}

impl Catalog<'_> {
    fn resolve(&mut self, canonical: &str, kind: &str) -> Result<Vec<Value>> {
        let (url, version) = canonical
            .split_once('|')
            .map_or((canonical, None), |(k, v)| (k, Some(v)));
        if !self.profiles.contains_key(url) {
            let name = url
                .strip_prefix(CORE)
                .with_context(|| format!("missing base {canonical}"))?;
            ensure!(
                !name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'),
                "invalid core name {name}"
            );
            let file = self.core.join(format!("StructureDefinition-{name}.json"));
            let sd =
                read_json(&file).context("install hl7.fhir.r4.core#4.0.1 in the package cache")?;
            ensure!(
                sd["url"] == url
                    && sd["version"] == "4.0.1"
                    && sd["resourceType"] == "StructureDefinition",
                "invalid R4 base {url}"
            );
            self.profiles.insert(url.into(), sd);
        }
        let sd = &self.profiles[url];
        ensure!(
            sd["type"] == kind && version.is_none_or(|v| sd["version"] == v),
            "base type/version mismatch {canonical}"
        );
        if let Some(elements) = self.expanded.get(url) {
            return Ok(elements.clone());
        }
        ensure!(self.active.insert(url.into()), "cyclic base {url}");
        let elements = if let Some(diff) = sd
            .pointer("/differential/element")
            .and_then(Value::as_array)
            .filter(|_| sd["derivation"] == "constraint")
        {
            let diff = diff.clone();
            let base = sd["baseDefinition"]
                .as_str()
                .context("missing baseDefinition")?
                .to_owned();
            let mut elements = self.resolve(&base, kind)?;
            let mut seen = BTreeSet::new();
            for change in &diff {
                let key = id(change)?;
                ensure!(seen.insert(key), "duplicate differential element {key}");
                self.apply(&mut elements, change)
                    .with_context(|| format!("applying {key}"))?;
            }
            elements
        } else {
            sd.pointer("/snapshot/element")
                .and_then(Value::as_array)
                .context("expected a constraint differential or existing snapshot")?
                .clone()
        };
        ensure!(
            elements.first().is_some_and(|e| e["id"] == kind),
            "invalid snapshot root for {canonical}"
        );
        self.active.remove(url);
        self.expanded.insert(url.into(), elements.clone());
        Ok(elements)
    }

    fn apply(&mut self, rows: &mut Vec<Value>, change: &Value) -> Result<()> {
        let key = id(change)?;
        if !rows.iter().any(|e| e["id"] == key) {
            if let Some(name) = change["sliceName"].as_str() {
                let prefix = key
                    .strip_suffix(&format!(":{name}"))
                    .context("slice name/id mismatch")?;
                ensure!(
                    !name.contains(['/', ':', '.']) && !name.is_empty(),
                    "unsupported reslicing"
                );
                let i = rows
                    .iter()
                    .position(|e| e["id"] == prefix)
                    .context("missing slice entry")?;
                ensure!(
                    rows[i]["slicing"].is_object(),
                    "expected a slicing declaration"
                );
                let mut slice = rows[i].clone();
                slice.as_object_mut().unwrap().remove("slicing");
                slice["id"] = json!(key);
                slice["min"] = json!(0);
                let mut branch = vec![slice];
                let mut end = i + 1;
                while end < rows.len() {
                    let child = id(&rows[end])?;
                    if let Some(suffix) = child.strip_prefix(&format!("{prefix}.")) {
                        let mut copy = rows[end].clone();
                        copy["id"] = json!(format!("{key}.{suffix}"));
                        branch.push(copy);
                    } else if !child.starts_with(&format!("{prefix}:")) {
                        break;
                    }
                    end += 1;
                }
                rows.splice(end..end, branch);
            } else {
                // Datatype children are inline only when a differential needs them.
                let (parent, _) = key.rsplit_once('.').context("unknown root")?;
                let i = rows
                    .iter()
                    .position(|e| e["id"] == parent)
                    .context("missing parent")?;
                let types = rows[i]["type"]
                    .as_array()
                    .context("cannot expand parent type")?;
                ensure!(types.len() == 1, "unsupported choice expansion");
                let code = types[0]["code"].as_str().context("unknown datatype")?;
                let base = types[0]
                    .pointer("/profile/0")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("{CORE}{code}"));
                let children = self.resolve(&base, code)?;
                let path = rows[i]["path"].as_str().context("missing parent path")?;
                ensure!(
                    !rows
                        .get(i + 1)
                        .is_some_and(|e| id(e).is_ok_and(|s| s.starts_with(&format!("{parent}.")))),
                    "unknown child {key}"
                );
                let mut branch = vec![];
                for mut child in children.into_iter().skip(1) {
                    let suffix = id(&child)?.strip_prefix(code).context("bad datatype id")?;
                    child["id"] = json!(format!("{parent}{suffix}"));
                    let suffix = child["path"]
                        .as_str()
                        .and_then(|s| s.strip_prefix(code))
                        .context("bad datatype path")?;
                    child["path"] = json!(format!("{path}{suffix}"));
                    branch.push(child);
                }
                rows.splice(i + 1..i + 1, branch);
            }
        }
        let row = rows
            .iter_mut()
            .find(|e| e["id"] == key)
            .context("unknown differential element")?;
        ensure!(row["path"] == change["path"], "path does not match base");
        overlay(row, change)
    }
}

fn maximum(v: &Value) -> Result<u64> {
    match v.as_str() {
        Some("*") => Ok(u64::MAX),
        Some(n) => Ok(n.parse()?),
        None => bail!("invalid max"),
    }
}

fn overlay(row: &mut Value, change: &Value) -> Result<()> {
    let old_min = row["min"].as_u64().context("invalid base min")?;
    let old_max = maximum(&row["max"])?;
    for (field, value) in change.as_object().context("invalid element")? {
        if field == "constraint" {
            if row[field].is_null() {
                row[field] = json!([])
            }
            let list = row[field].as_array_mut().context("invalid constraints")?;
            for item in value.as_array().context("invalid constraint list")? {
                let key = item["key"].as_str().context("missing invariant key")?;
                if let Some(old) = list.iter_mut().find(|v| v["key"] == key) {
                    *old = item.clone();
                } else {
                    list.push(item.clone())
                }
            }
        } else {
            ensure!(field != "base", "cannot change element base");
            if field.starts_with("fixed") {
                ensure!(
                    row[field].is_null() || row[field] == *value,
                    "cannot replace an inherited fixed value"
                );
            }
            row[field] = value.clone();
        }
    }
    let min = row["min"].as_u64().context("invalid min")?;
    let max = maximum(&row["max"])?;
    ensure!(
        min >= old_min && max <= old_max && min <= max,
        "incompatible cardinality"
    );
    Ok(())
}
