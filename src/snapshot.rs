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
    versions: &'a BTreeMap<String, String>,
    profiles: BTreeMap<String, Value>,
    expanded: BTreeMap<String, Vec<Value>>,
    active: BTreeSet<String>,
}

pub fn expand(
    project: &mut Project,
    deps: &[Resource],
    cache: &Path,
    versions: &BTreeMap<String, String>,
) -> Result<()> {
    let core = cache.join("hl7.fhir.r4.core#4.0.1/package");
    let mut catalog = Catalog {
        core: &core,
        versions,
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
    // Preserve narrowing and typed slices established by published dependencies.
    // Always recompute local constraints, even when a stale snapshot is supplied.
    for resource in deps {
        let sd = &resource.data;
        // The R4 SDC 3.0.0 QuestionnaireResponse snapshot predates
        // versioned core bindings. Rebuild it from the R4 base.
        if sd["resourceType"] == "StructureDefinition"
            && !(sd["url"]
                == "http://hl7.org/fhir/uv/sdc/StructureDefinition/sdc-questionnaireresponse"
                && sd["version"] == "3.0.0")
            && let Some(elements) = sd.pointer("/snapshot/element").and_then(Value::as_array)
            && elements
                .first()
                .is_some_and(|e| e["id"].is_string() && e["id"] == sd["type"])
        {
            let mut inherited = elements.clone();
            correct_vital_signs(&mut inherited, false);
            catalog.expanded.insert(
                sd["url"].as_str().context("missing profile url")?.into(),
                inherited,
            );
        }
    }
    let local = project
        .resources
        .values()
        .filter_map(|r| r.data["url"].as_str().map(String::from))
        .collect::<BTreeSet<_>>();
    for resource in project.resources.values_mut() {
        let sd = &mut resource.data;
        if sd["resourceType"] != "StructureDefinition" {
            continue;
        }
        if let Some(diff) = sd
            .pointer_mut("/differential/element")
            .and_then(Value::as_array_mut)
            && let Some((root, _)) = diff
                .first()
                .and_then(|e| e["path"].as_str())
                .and_then(|p| p.split_once('.'))
        {
            diff.insert(0, json!({"id":root,"path":root}));
        }
        let url = sd["url"].as_str().context("missing profile url")?;
        let mut elements = catalog
            .resolve(url, sd["type"].as_str().context("missing profile type")?)
            .with_context(|| format!("expanding {url}"))?;
        for row in &mut elements {
            catalog.profile_rules(row)?;
            if let Some(profile) = row
                .pointer("/type/0/profile/0")
                .and_then(Value::as_str)
                .and_then(|u| u.split('|').next())
                && let Some(def) = catalog.profiles.get(profile)
                && (profile.starts_with(CORE) || local.contains(profile))
            {
                annotate_profile(row, def);
            }
        }
        sd["snapshot"] = json!({"element":elements});
    }
    Ok(())
}

fn id(element: &Value) -> Result<&str> {
    element["id"].as_str().context("missing element id")
}

// Some differentials carry stale child ids after renaming a slice. Java
// rebuilds these from the ordered path and the enclosing sliceName.
pub fn repair_slice_ids(project: &mut Project) -> Result<()> {
    for resource in project.resources.values_mut() {
        let sd = &mut resource.data;
        if sd["resourceType"] == "StructureDefinition"
            && let Some(diff) = sd
                .pointer_mut("/differential/element")
                .and_then(Value::as_array_mut)
        {
            align_slices(diff)?;
        }
    }
    Ok(())
}

// Apply the Publisher R4 correction to the declaring core or inherited
// snapshots before overlaying local differentials, which always take priority.
fn correct_vital_signs(elements: &mut [Value], core: bool) {
    for row in elements {
        for rule in row
            .get_mut("constraint")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if (core || rule["source"] == "http://hl7.org/fhir/StructureDefinition/vitalsigns")
                && rule["key"] == "vs-1"
                && rule["expression"] == "($this as dateTime).toString().length() >= 8"
            {
                rule["expression"] =
                    json!("$this is dateTime implies $this.toString().length() >= 10");
            }
        }
    }
}

// Publisher annotates profiled primitives in the companion array.
// Keep authored metadata intact and never infer a constraint mode for
// alternatives, extension slices or an unresolved profile version.
fn annotate_profile(row: &mut Value, profile: &Value) {
    let Some([ty]) = row["type"].as_array().map(Vec::as_slice) else {
        return;
    };
    let Some([canonical]) = ty["profile"].as_array().map(Vec::as_slice) else {
        return;
    };
    if ty["code"] == "Extension"
        || ty["code"] != profile["type"]
        || !ty["_profile"].is_null()
        || canonical
            .as_str()
            .and_then(|u| u.split_once('|'))
            .is_some_and(|(_, v)| profile["version"] != v)
    {
        return;
    }
    let mode = match profile["kind"].as_str() {
        Some("resource") if row["base"]["path"] == "Bundle.entry.resource" => "partial",
        Some("complex-type") => "full",
        _ => return,
    };
    row["type"][0]["_profile"] = json!([{"extension":[{"url":"http://hl7.org/fhir/tools/StructureDefinition/type-profile-constraints","valueCode":mode}]}]);
}

fn align_slices(diff: &mut [Value]) -> Result<()> {
    let declared = diff
        .iter()
        .filter(|e| e["sliceName"].is_string())
        .map(|e| id(e).map(str::to_owned))
        .collect::<Result<BTreeSet<_>>>()?;
    let mut active: Option<(String, String)> = None;
    for e in diff {
        let path = e["path"].as_str().context("missing path")?;
        if let Some(name) = e["sliceName"].as_str() {
            active = Some((path.to_owned(), format!("{path}:{name}")));
        } else if let Some((parent, slice)) = &active {
            if let Some(tail) = path.strip_prefix(&format!("{parent}.")) {
                if let Some(old) = id(e)?.strip_suffix(&format!(".{tail}"))
                    && old.starts_with(&format!("{parent}:"))
                    && !declared.contains(old)
                {
                    e["id"] = json!(format!("{slice}.{tail}"));
                }
            } else {
                active = None;
            }
        }
    }
    Ok(())
}

impl Catalog<'_> {
    // Single datatype profiles can introduce additional root invariants.
    // Apply only the differential rules, not every constraint in the type.
    fn profile_rules(&mut self, row: &mut Value) -> Result<()> {
        let Some([ty]) = row["type"].as_array().map(Vec::as_slice) else {
            return Ok(());
        };
        let Some([profile]) = ty["profile"].as_array().map(Vec::as_slice) else {
            return Ok(());
        };
        let Some(profile) = profile.as_str() else {
            return Ok(());
        };
        if ty["code"] == "Extension" {
            let mut rules = json!({});
            let (url, ver) = profile
                .split_once('|')
                .map_or((profile, None), |(u, v)| (u, Some(v)));
            if let Some(sd) = self.profiles.get(url)
                && sd["type"] == "Extension"
                && ver.is_none_or(|v| sd["version"] == v)
                && let Some(root) = sd.pointer("/differential/element/0")
                && root["path"] == "Extension"
                && let Some(constraints) = root["constraint"].as_array()
            {
                let additional: Vec<_> = constraints
                    .iter()
                    .filter(|rule| {
                        !row["constraint"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|r| r["key"] == rule["key"])
                    })
                    .collect();
                if !additional.is_empty() {
                    rules["constraint"] = json!(additional);
                }
            }
            return overlay(row, &rules);
        }
        let Some(code) = ty["code"].as_str() else {
            return Ok(());
        };
        let url = profile.split('|').next().unwrap();
        if !self.profiles.contains_key(url)
            && url.strip_prefix(CORE).is_some_and(|id| {
                !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
            && self
                .core
                .join(format!("StructureDefinition-{}.json", &url[CORE.len()..]))
                .is_file()
        {
            self.resolve(profile, code)?;
        }
        if self
            .profiles
            .get(url)
            .is_some_and(|sd| sd["kind"] == "resource" && sd["type"] == code)
            && (row["mustSupport"].is_null() || row["base"]["path"] == "Bundle.entry.resource")
        {
            let base = self.resolve(profile, code)?;
            if let Some(root) = base.first() {
                if row["mustSupport"].is_null() && root["mustSupport"] == true {
                    row["mustSupport"] = json!(true);
                }
                if row["base"]["path"] == "Bundle.entry.resource" && root["isSummary"].is_boolean()
                {
                    row["isSummary"] = root["isSummary"].clone();
                }
            }
            return Ok(());
        }
        if let Some(sd) = self.profiles.get(url)
            && sd["kind"] == "complex-type"
            && sd["type"] == code
            && let Some(root) = sd.pointer("/differential/element/0")
            && root["path"] == code
            && root["constraint"].is_array()
        {
            overlay(row, &json!({"constraint":root["constraint"]}))?;
        }
        Ok(())
    }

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
            let mut sd =
                read_json(&file).context("install hl7.fhir.r4.core#4.0.1 in the package cache")?;
            ensure!(
                sd["url"] == url
                    && sd["version"] == "4.0.1"
                    && sd["resourceType"] == "StructureDefinition",
                "invalid R4 base {url}"
            );
            crate::canonical::pin_core(&mut sd, self.versions);
            if name == "vitalsigns"
                && let Some(elements) = sd
                    .pointer_mut("/differential/element")
                    .and_then(Value::as_array_mut)
            {
                correct_vital_signs(elements, true);
            }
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
            // Keep a profiled datatype's invariants if the differential
            // restates its type without the original profile URL.
            for row in &mut elements {
                if row.pointer("/type/0/profile/0").is_some()
                    && row["type"][0]["code"] != "Extension"
                {
                    self.profile_rules(row)?;
                }
            }
            let mut seen = BTreeSet::new();
            for change in &diff {
                let key = id(change)?;
                ensure!(seen.insert(key), "duplicate differential element {key}");
                let change = normalize_choices(&mut elements, change)?;
                self.apply(&mut elements, &change, &base)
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

    fn ensure_entry(&mut self, rows: &mut Vec<Value>, key: &str) -> Result<usize> {
        if let Some(i) = rows.iter().position(|e| e["id"] == key) {
            return Ok(i);
        }
        ensure!(key.matches('.').count() < 100, "element nesting too deep");
        // Datatype children are inline only when a differential needs them.
        let (parent, _) = key.rsplit_once('.').context("unknown root")?;
        let i = self.ensure_entry(rows, parent)?;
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

        rows.iter()
            .position(|e| e["id"] == key)
            .context("unknown differential element")
    }

    fn apply(&mut self, rows: &mut Vec<Value>, change: &Value, base: &str) -> Result<()> {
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
                let i = self.ensure_entry(rows, prefix)?;
                if rows[i]["slicing"].is_null()
                    && rows[i]
                        .pointer("/type/0/code")
                        .is_some_and(|code| code == "Extension")
                {
                    rows[i]["slicing"] = json!({"discriminator":[{"type":"value","path":"url"}],"ordered":false,"rules":"open"});
                }
                ensure!(
                    rows[i]["slicing"].is_object(),
                    "expected a slicing declaration"
                );
                let inherited = &self.expanded[base.split('|').next().unwrap()];
                let mut slice = rows[i].clone();
                if let Some(parent) = inherited.iter().find(|e| e["id"] == prefix) {
                    if let Some(rules) = parent.get("constraint") {
                        slice["constraint"] = rules.clone();
                    } else {
                        slice.as_object_mut().unwrap().remove("constraint");
                    }
                }
                slice.as_object_mut().unwrap().remove("slicing");
                slice.as_object_mut().unwrap().remove("mustSupport");
                // A new DomainResource extension slicing group carries
                // ele-1. Reusing a sliced base preserves its existing conditions.
                if slice["base"]["path"] == "DomainResource.extension"
                    && !inherited
                        .iter()
                        .any(|prior| prior["id"] == prefix && prior["slicing"].is_object())
                    && slice["condition"].is_null()
                {
                    slice["condition"] = json!(["ele-1"]);
                }
                slice["id"] = json!(key);
                slice["min"] = json!(0);
                let mut branch = vec![slice];
                let mut end = i + 1;
                while end < rows.len() {
                    let child = id(&rows[end])?;
                    if let Some(suffix) = child.strip_prefix(&format!("{prefix}.")) {
                        // Children of a slice start from the base definition, before
                        // sibling differential changes to the unsliced element.
                        let Some(mut copy) = inherited.iter().find(|e| e["id"] == child).cloned()
                        else {
                            end += 1;
                            continue;
                        };
                        copy["id"] = json!(format!("{key}.{suffix}"));
                        branch.push(copy);
                    } else if !child.starts_with(&format!("{prefix}:")) {
                        break;
                    }
                    end += 1;
                }
                rows.splice(end..end, branch);
            } else {
                self.ensure_entry(rows, key)?;
            }
        }
        let row = rows
            .iter_mut()
            .find(|e| e["id"] == key)
            .context("unknown differential element")?;
        ensure!(row["path"] == change["path"], "path does not match base");
        // Keep the base modifier semantics of an existing choice. The
        // author's flag and rationale remain in the differential.
        if row["path"].as_str().is_some_and(|p| p.ends_with("[x]"))
            && row["isModifier"].is_boolean()
            && change.get("isModifier").is_some()
            && row["isModifier"] != change["isModifier"]
        {
            let mut narrowed = change.clone();
            let fields = narrowed.as_object_mut().context("invalid choice")?;
            fields.remove("isModifier");
            fields.remove("isModifierReason");
            return overlay(row, &narrowed);
        }
        overlay(row, change)
    }
}

// R4 allows a typed choice in the differential (e.g. valueQuantity).
// In a snapshot the path stays value[x] and the id identifies its type slice.
fn choice_types(header: &Value, stem: &str) -> Result<Vec<(String, Value)>> {
    let types = header["type"].as_array().context("missing choice types")?;
    let mut alternatives = Vec::new();
    for ty in types {
        let code = ty["code"].as_str().context("missing choice code")?;
        let mut chars = code.chars();
        let first = chars
            .next()
            .context("empty choice code")?
            .to_ascii_uppercase();
        let name = format!("{stem}{first}{}", chars.as_str());
        alternatives.push((name, ty.clone()));
    }
    Ok(alternatives)
}
fn insert_choices(
    rows: &mut Vec<Value>,
    index: usize,
    alternatives: Vec<(String, Value)>,
) -> Result<()> {
    let header = &rows[index];
    let prefix = id(header)?.to_owned();
    let mut template = header.clone();
    template.as_object_mut().unwrap().remove("slicing");
    template["min"] = json!(0);
    rows.splice(
        index + 1..index + 1,
        alternatives.into_iter().map(|(name, ty)| {
            let mut slice = template.clone();
            slice["id"] = json!(format!("{prefix}:{name}"));
            slice["sliceName"] = json!(name);
            if !matches!(
                ty["code"].as_str(),
                Some(
                    "code"
                        | "Coding"
                        | "CodeableConcept"
                        | "Quantity"
                        | "Range"
                        | "string"
                        | "uri"
                        | "url"
                        | "canonical"
                )
            ) {
                slice.as_object_mut().unwrap().remove("binding");
            }
            slice["type"] = json!([ty]);
            slice
        }),
    );
    Ok(())
}

fn normalize_choices(rows: &mut Vec<Value>, change: &Value) -> Result<Value> {
    let mut result = change.clone();
    // Explicit type slicing of a single-valued choice also displays the
    // unconstrained alternatives in the Publisher snapshot.
    if let Some(base) = id(change)?.strip_suffix("[x]")
        && change["slicing"]["rules"] == "open"
        && change["slicing"]["discriminator"] == json!([{"type":"type","path":"$this"}])
        && change["type"].is_null()
        && let Some(index) = rows.iter().position(|r| r["id"] == change["id"])
        && rows[index]["max"] == "1"
        && rows[index]["slicing"].is_null()
    {
        let alternatives = choice_types(&rows[index], base.rsplit('.').next().unwrap())?;
        if alternatives.len() > 1 {
            result["slicing"]["rules"] = json!("closed");
            insert_choices(rows, index, alternatives)?;
        }
    }
    let mut key = String::new();
    let mut path = change["path"]
        .as_str()
        .context("missing path")?
        .split('.')
        .map(str::to_owned)
        .collect::<Vec<_>>();
    for (level, part) in id(change)?.split('.').enumerate() {
        if level != 0 {
            key.push('.');
        }
        let start = key.len();
        key.push_str(part);
        if rows.iter().any(|e| e["id"] == key) || part.contains([':', '[']) {
            continue;
        }
        let Some((index, stem)) = rows.iter().enumerate().find_map(|(i, e)| {
            let stem = e["id"]
                .as_str()?
                .strip_suffix("[x]")?
                .strip_prefix(&key[..start])?;
            (!stem.contains('.') && part.strip_prefix(stem)?.starts_with(char::is_uppercase))
                .then_some((i, stem.to_owned()))
        }) else {
            continue;
        };
        ensure!(
            path.get(level).map(String::as_str) == Some(part),
            "choice path mismatch"
        );
        let header = &mut rows[index];
        let prefix = id(header)?.to_owned();
        let mut alternatives = choice_types(header, &stem)?;
        let chosen = alternatives
            .iter()
            .position(|(name, _)| name == part)
            .context("invalid choice type")?;
        let ty = alternatives.remove(chosen);
        alternatives.insert(0, ty);
        let last = level + 1 == path.len();
        if last {
            ensure!(
                change["type"].is_null()
                    || change["type"]
                        .as_array()
                        .is_some_and(|t| t.len() == 1 && t[0]["code"] == alternatives[0].1["code"]),
                "choice type mismatch"
            );
            result["sliceName"] = json!(part);
        }
        if header["slicing"].is_null() {
            if last && change["min"] == 1 && header["max"] == "1" {
                header["type"] = json!([alternatives[0].1]);
                header["min"] = json!(1);
                alternatives.truncate(1);
            }
            header["slicing"] = json!({"discriminator":[{"type":"type","path":"$this"}],"ordered":false,"rules":"closed"});
            insert_choices(rows, index, alternatives)?;
        }
        key = format!("{prefix}:{part}");
        ensure!(
            rows.iter().any(|e| e["id"] == key),
            "missing type slice {key}"
        );
        path[level] = format!("{stem}[x]");
    }
    result["id"] = json!(key);
    result["path"] = json!(path.join("."));
    Ok(result)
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
        if matches!(field.as_str(), "slicing" | "binding") && row[field].is_object() {
            // Additional min/max bindings constrain the old value set. A
            // differential which replaces that set must restate its limits.
            if field == "binding"
                && value["valueSet"].is_string()
                && row[field]["valueSet"] != value["valueSet"]
                && let Some(ext) = row[field]["extension"].as_array_mut()
            {
                ext.retain(|x|!matches!(x["url"].as_str(),
                        Some("http://hl7.org/fhir/StructureDefinition/elementdefinition-maxValueSet"|"http://hl7.org/fhir/StructureDefinition/elementdefinition-minValueSet")));
            }
            for (k, v) in value.as_object().context("invalid element property")? {
                row[field][k] = v.clone();
            }
        } else if field == "condition" {
            if row[field].is_null() {
                row[field] = json!([]);
            }
            let list = row[field].as_array_mut().context("invalid conditions")?;
            for condition in value.as_array().context("invalid condition list")? {
                if !list.contains(condition) {
                    list.push(condition.clone());
                }
            }
        } else if field == "constraint" {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choice_modifiers_are_inherited_without_changing_the_differential() {
        let mut catalog = Catalog {
            core: Path::new("."),
            versions: &BTreeMap::new(),
            profiles: BTreeMap::new(),
            expanded: BTreeMap::new(),
            active: BTreeSet::new(),
        };
        let mut elements = vec![
            json!({"id":"Observation.value[x]","path":"Observation.value[x]","min":0,"max":"1","isModifier":false}),
        ];
        let change = json!({"id":"Observation.value[x]","path":"Observation.value[x]","min":1,"isModifier":true,"isModifierReason":"authored"});
        catalog.apply(&mut elements, &change, "urn:base").unwrap();
        assert_eq!(elements[0]["isModifier"], false);
        assert!(elements[0].get("isModifierReason").is_none());
        assert_eq!(elements[0]["min"], 1);
        assert_eq!(change["isModifierReason"], "authored");
    }
    #[test]
    fn profiled_type_annotation_never_overwrites_metadata_or_mismatches_a_version() {
        let mut e = json!({"type":[{"code":"Quantity","profile":["urn:q|1"]}]});
        let mut def = json!({"type":"Quantity","kind":"complex-type","version":"2"});
        annotate_profile(&mut e, &def);
        assert!(e["type"][0].get("_profile").is_none());
        def["version"] = json!("1");
        annotate_profile(&mut e, &def);
        assert_eq!(
            e["type"][0]["_profile"][0]["extension"][0]["valueCode"],
            "full"
        );
        e["type"][0]["_profile"] = json!([{"id":"authored"}]);
        annotate_profile(&mut e, &def);
        assert_eq!(e["type"][0]["_profile"][0]["id"], "authored");
    }
    #[test]
    fn inherit_extension_rules_once_without_overwriting_authored_constraints() {
        let mut catalog = Catalog {
            core: Path::new("."),
            versions: &BTreeMap::new(),
            profiles: BTreeMap::new(),
            expanded: BTreeMap::new(),
            active: BTreeSet::new(),
        };
        catalog.profiles.insert("urn:child".into(),json!({"type":"Extension","version":"2","differential":{"element":[{"path":"Extension","constraint":[{"key":"x","expression":"true"},{"key":"y","expression":"false"}]}]}}));
        let mut e = json!({"min":0,"max":"1","type":[{"code":"Extension","profile":["urn:child|1"]}],"constraint":[{"key":"y","expression":"true"}]});
        catalog.profile_rules(&mut e).unwrap();
        assert_eq!(e["constraint"].as_array().unwrap().len(), 1);
        e["type"][0]["profile"][0] = json!("urn:child|2");
        catalog.profile_rules(&mut e).unwrap();
        catalog.profile_rules(&mut e).unwrap();
        assert_eq!(
            e["constraint"],
            json!([{"key":"y","expression":"true"},{"key":"x","expression":"true"}])
        );
    }

    #[test]
    fn vital_signs_erratum_requires_core_provenance() {
        let mut elements = [
            json!({"constraint":[{"key":"vs-1","expression":"($this as dateTime).toString().length() >= 8"}]}),
        ];
        let original = elements.clone();
        correct_vital_signs(&mut elements, false);
        assert_eq!(elements, original);
        elements[0]["constraint"][0]["source"] =
            json!("http://hl7.org/fhir/StructureDefinition/vitalsigns");
        correct_vital_signs(&mut elements, false);
        assert_eq!(
            elements[0]["constraint"][0]["expression"],
            "$this is dateTime implies $this.toString().length() >= 10"
        );
    }

    fn choices() -> Vec<Value> {
        vec![json!({"id":"Observation.component:bp.value[x]",
            "path":"Observation.component.value[x]","min":0,"max":"1",
            "type":[{"code":"boolean"},{"code":"Quantity"}],
            "binding":{"strength":"example","valueSet":"urn:base"}})]
    }

    #[test]
    fn explicit_type_slicing_preserves_differential_and_builds_all_alternatives() {
        let mut rows = choices();
        let change = json!({"id":"Observation.component:bp.value[x]","path":"Observation.component.value[x]","slicing":{"rules":"open","discriminator":[{"type":"type","path":"$this"}]}});
        let header = normalize_choices(&mut rows, &change).unwrap();
        assert_eq!(change["slicing"]["rules"], "open");
        assert_eq!(header["slicing"]["rules"], "closed");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2]["sliceName"], "valueQuantity");
        assert!(rows[1].get("binding").is_none());
    }
    #[test]
    fn typed_children_keep_their_parent_slice_and_generic_path() {
        let mut rows = choices();
        let change = json!({"id":"Observation.component:bp.valueQuantity","path":"Observation.component.valueQuantity"});
        let slice = normalize_choices(&mut rows, &change).unwrap();
        assert_eq!(
            slice["id"],
            "Observation.component:bp.value[x]:valueQuantity"
        );
        assert_eq!(rows[0]["slicing"]["rules"], "closed");
        assert_eq!(rows[1]["binding"]["valueSet"], "urn:base");
        assert!(rows[2].get("binding").is_none());
        let child=normalize_choices(&mut rows,&json!({"id":"Observation.component:bp.valueQuantity.code","path":"Observation.component.valueQuantity.code"})).unwrap();
        assert_eq!(
            child["id"],
            "Observation.component:bp.value[x]:valueQuantity.code"
        );
        assert_eq!(child["path"], "Observation.component.value[x].code");
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn mandatory_typed_choice_narrows_non_repeating_header() {
        let mut rows = choices();
        let mut change = json!({"id":"Observation.component:bp.valueQuantity","path":"Observation.component.valueQuantity","min":1});
        change["type"] = json!([{"code":"boolean"}]);
        assert!(normalize_choices(&mut rows, &change).is_err());
        change["type"] = json!([{"code":"Quantity"}]);
        normalize_choices(&mut rows, &change).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["min"], 1);
        assert_eq!(rows[0]["type"], change["type"]);
        assert!(normalize_choices(&mut rows,&json!({"id":"Observation.component:bp.valueBoolean","path":"Observation.component.valueBoolean"})).is_err());
    }

    #[test]
    fn rename_only_undeclared_children_inside_a_slice() {
        let mut diff = vec![
            json!({"id":"Extension.extension:a","path":"Extension.extension","sliceName":"a"}),
            json!({"id":"Extension.extension:old.value[x]","path":"Extension.extension.value[x]"}),
            json!({"id":"Extension.extension:b.url","path":"Extension.extension.url"}),
            json!({"id":"Extension.extension:b","path":"Extension.extension","sliceName":"b"}),
        ];
        align_slices(&mut diff).unwrap();
        assert_eq!(diff[1]["id"], "Extension.extension:a.value[x]");
        assert_eq!(diff[2]["id"], "Extension.extension:b.url");
    }

    #[test]
    fn binding_replacement_drops_obsolete_limits_only() {
        let mut row = json!({"min":0,"max":"1","binding":{"valueSet":"urn:old","extension":[
            {"url":"http://hl7.org/fhir/StructureDefinition/elementdefinition-maxValueSet","valueCanonical":"urn:max"},
            {"url":"urn:other","valueString":"keep"}]}});
        overlay(&mut row, &json!({"binding":{"valueSet":"urn:new"}})).unwrap();
        assert_eq!(
            row["binding"]["extension"],
            json!([{"url":"urn:other","valueString":"keep"}])
        );
    }

    #[test]
    fn partial_binding_and_new_condition_preserve_inherited_rules() {
        let mut row = choices().remove(0);
        row["condition"] = json!(["first"]);
        overlay(
            &mut row,
            &json!({"binding":{"strength":"required"},"condition":["first","second"]}),
        )
        .unwrap();
        assert_eq!(row["binding"]["valueSet"], "urn:base");
        assert_eq!(row["binding"]["strength"], "required");
        assert_eq!(row["condition"], json!(["first", "second"]));
    }
}
