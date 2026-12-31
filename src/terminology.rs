//! Offline publication diagnostics for coded data and canonical references.
use crate::{
    Issue,
    project::{Project, Resource, read_json},
};
use anyhow::Result;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

const UCUM: &str = "http://unitsofmeasure.org";
const LOINC: &str = "http://loinc.org";
const ISO: &str = "urn:iso:std:iso:3166";

#[derive(Default)]
struct Catalog<'a> {
    versions: BTreeMap<String, BTreeSet<String>>,
    external: BTreeSet<String>,
    systems: BTreeSet<String>,
    profiles: BTreeMap<&'a str, &'a Value>,
    sets: BTreeMap<&'a str, &'a Value>,
    vital_codes: BTreeSet<String>,
    pinning: bool,
    statuses: BTreeMap<String, String>,
    core_bindings: BTreeMap<String, String>,
    format_systems: BTreeSet<String>,
    deprecated: BTreeSet<(&'a str, &'a str)>,
}

fn rows(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn binding<'a>(sd: Option<&'a Value>, field: &str) -> Option<&'a Value> {
    let elements = &sd?["snapshot"]["element"];
    if let Some(b) = rows(elements)
        .find(|e| e["id"] == field)
        .and_then(|e| e.get("binding"))
    {
        return Some(b);
    }
    // A unique typed choice can carry the binding instead of its header.
    let mut bindings = rows(elements)
        .filter(|e| e["path"] == field && e["sliceName"] == "valueCodeableConcept")
        .filter_map(|e| e.get("binding"));
    let first = bindings.next()?;
    bindings.next().is_none().then_some(first)
}
fn deprecated<'a>(system: &'a str, data: &'a Value, set: &mut BTreeSet<(&'a str, &'a str)>) {
    for concept in rows(&data["concept"]) {
        if rows(&concept["property"])
            .any(|p| p["code"] == "status" && p["valueCode"] == "deprecated")
            && let Some(code) = concept["code"].as_str()
        {
            set.insert((system, code));
        }
        deprecated(system, concept, set);
    }
}
impl<'a> Catalog<'a> {
    fn confirmed_coding(&self, vs: &str, codes: &Value) -> bool {
        let (url, version) = vs.split_once('|').map_or((vs, None), |(u, v)| (u, Some(v)));
        let Some(set) = self.sets.get(url) else {
            return false;
        };
        if version.is_some_and(|v| set["version"] != v) {
            return false;
        }
        rows(&set["expansion"]["contains"]).any(|member| {
            member["code"].is_string()
                && member["system"].is_string()
                && rows(codes).any(|c| {
                    c["code"] == member["code"]
                        && c["system"] == member["system"]
                        && (c["display"].is_null() || c["display"] == member["display"])
                        && (c["version"].is_null() || c["version"] == member["version"])
                })
        })
    }

    fn release(&self, binding: &Value, system: &str) -> Option<&'a str> {
        let mut queue = vec![binding["valueSet"].as_str()?];
        let mut seen = BTreeSet::new();
        while let Some(url) = queue.pop() {
            if !seen.insert(url) {
                continue;
            }
            let Some(&set) = self.sets.get(url.split('|').next()?) else {
                continue;
            };
            for inc in rows(&set["compose"]["include"]) {
                if inc["system"] == system && inc["version"].is_string() {
                    return inc["version"].as_str();
                }
                queue.extend(rows(&inc["valueSet"]).filter_map(Value::as_str));
            }
        }
        None
    }

    fn index(&mut self, cache: &Path, id: &str) -> Result<()> {
        let Some((name, ver)) = id.split_once('#') else {
            return Ok(());
        };
        if !crate::package::token(name) || !crate::package::token(ver) {
            return Ok(());
        }
        let dir = cache.join(id).join("package");
        let file = dir.join(".index.json");
        if !file.is_file() || !file.canonicalize()?.starts_with(dir.canonicalize()?) {
            return Ok(());
        }
        let index = read_json(&file)?;
        for row in index["files"].as_array().into_iter().flatten() {
            let Some(url) = row["url"].as_str() else {
                continue;
            };
            if row["resourceType"] == "CodeSystem" {
                self.systems.insert(url.to_owned());
                // Version 1 package indexes omit CodeSystem.content. Java rewrites
                // these indexes on first use. Read the original files in place.
                let mut external = row["content"] == "not-present";
                if index["index-version"] == 1
                    && row["content"].is_null()
                    && let Some(name) = row["filename"]
                        .as_str()
                        .filter(|name| crate::package::token(name) && name.ends_with(".json"))
                {
                    let path = dir.join(name);
                    if path.is_file() && !path.is_symlink() {
                        let cs = read_json(&path)?;
                        external = cs["resourceType"] == "CodeSystem"
                            && cs["url"] == url
                            && cs["content"] == "not-present";
                    }
                }
                if external {
                    self.external.insert(url.to_owned());
                }
            }
            if let Some(version) = row["version"].as_str() {
                self.versions
                    .entry(url.into())
                    .or_default()
                    .insert(version.into());
            }
        }
        Ok(())
    }
}

struct Checks<'a, 'b> {
    catalog: &'a Catalog<'a>,
    file: &'a str,
    issues: &'b mut Vec<Issue>,
    reported_extensions: &'b mut BTreeSet<String>,
    vital: bool,
}

impl Checks<'_, '_> {
    fn report(&mut self, severity: &'static str, code: &str, path: &str, message: String) {
        self.issues.push(Issue {
            severity,
            code: code.into(),
            file: self.file.into(),
            path: path.into(),
            message,
        });
    }
    fn warn(&mut self, code: &str, path: &str, message: String) {
        self.report("warning", code, path, message)
    }
    fn hint(&mut self, code: &str, path: &str, message: String) {
        self.report("information", code, path, message)
    }
    fn ambiguous(&mut self, path: &str, url: &Value) {
        if let Some(url) = url.as_str()
            && let Some(versions) = self.catalog.versions.get(url)
            && versions.len() > 1
        {
            self.warn(
                "multiple-canonical-versions",
                path,
                format!("Specify a version for {url}. Available versions {versions:?}."),
            );
        }
    }
    fn unresolved(&mut self, path: &str, url: &str) {
        self.warn(
            "unresolved-url",
            path,
            format!("No local definition for URL {url}."),
        );
    }
    fn extension_status(&mut self, url: &Value, path: &str) {
        if let Some(url) = url.as_str()
            && let Some(status) = self.catalog.statuses.get(url.split('|').next().unwrap())
            && matches!(status.as_str(), "draft" | "retired")
            && self.reported_extensions.insert(url.to_owned())
        {
            self.hint(
                "extension-status",
                path,
                format!("Referenced extension {url} is {status}."),
            );
        }
    }
    fn definition(&mut self, r: &Value) {
        if r["resourceType"] == "StructureDefinition" {
            for part in ["snapshot", "differential"] {
                for (i, e) in r[part]["element"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    let path = format!("StructureDefinition.{part}.element[{i}]");
                    for (j, ext) in rows(&e["binding"]["extension"]).enumerate() {
                        self.extension_status(
                            &ext["url"],
                            &format!("{path}.binding.extension[{j}]"),
                        );
                    }
                    for (t, ty) in rows(&e["type"]).enumerate() {
                        for (j, ext) in rows(&ty["extension"]).enumerate() {
                            self.extension_status(
                                &ext["url"],
                                &format!("{path}.type[{t}].extension[{j}]"),
                            );
                        }
                        if ty["code"] == "Extension" && part == "snapshot" {
                            for url in rows(&ty["profile"]) {
                                self.extension_status(url, e["path"].as_str().unwrap_or(&path));
                            }
                        }
                    }
                    self.ambiguous(
                        &format!("{path}.binding.valueSet"),
                        &e["binding"]["valueSet"],
                    );
                    for (t, ty) in e["type"].as_array().into_iter().flatten().enumerate() {
                        for (j, url) in ty["profile"].as_array().into_iter().flatten().enumerate() {
                            self.ambiguous(&format!("{path}.type[{t}].profile[{j}]"), url);
                        }
                    }
                    for (j, d) in e["slicing"]["discriminator"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .enumerate()
                    {
                        if d["type"] == "pattern" {
                            self.hint("pattern-discriminator",&format!("{path}.slicing.discriminator[{j}]"),"R5 deprecates pattern discriminators. Consider value with a pattern.".into());
                        }
                    }
                    for field in ["patternCoding", "fixedCoding"] {
                        if e[field]["system"] == LOINC
                            && let Some(code) = e[field]["code"].as_str()
                        {
                            self.offline(
                                &format!(
                                    "{path}.{}.ofType(Coding)",
                                    field.trim_end_matches("Coding")
                                ),
                                LOINC,
                                code,
                            );
                        }
                    }
                }
            }
        }
        if r["resourceType"] == "ValueSet" {
            for (i, inc) in r["compose"]["include"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let path = format!("ValueSet.compose.include[{i}]");
                let Some(system) = inc["system"].as_str() else {
                    continue;
                };
                if inc.get("version").is_none() && !self.catalog.pinning {
                    self.ambiguous(&format!("{path}.system"), &inc["system"]);
                }
                if !self.catalog.external.contains(system) {
                    self.hint(
                        "offline-concepts",
                        &path,
                        "Concepts in this include have not been checked by a terminology service."
                            .into(),
                    );
                }
                if self.catalog.external.contains(system) {
                    self.warn(
                        "external-include",
                        &path,
                        format!("The local CodeSystem {system} has content not-present."),
                    );
                } else if !self.catalog.systems.contains(system)
                    && external_url(system)
                    && !system.ends_with('/')
                {
                    self.unresolved(&format!("{path}.system"), system);
                }
            }
        }
    }
    fn offline(&mut self, path: &str, system: &str, code: &str) {
        self.warn(
            "offline-code",
            path,
            format!("Cannot validate {system}#{code} without terminology services."),
        );
    }
    fn no_content(&mut self, path: &str, system: &str) {
        self.warn(
            "no-code-content",
            path,
            format!("The local definition of {system} provides no codes for validation."),
        );
    }
    fn coding(
        &mut self,
        v: &Value,
        path: &str,
        system: &str,
        code: &str,
        profile: Option<&Value>,
        element: &str,
    ) {
        let bound = binding(profile, element.strip_suffix(".coding").unwrap_or(element));
        let version = v["version"].as_str().or_else(|| {
            bound
                .filter(|b| b["strength"] == "required" || element.contains(".value[x]"))
                .and_then(|b| self.catalog.release(b, system))
        });
        if self.catalog.deprecated.contains(&(system, code)) {
            self.warn(
                "deprecated-concept",
                path,
                format!("The concept {system}#{code} is deprecated."),
            );
        }
        let catalog = self.catalog;
        let mismatch = catalog.versions.get(system).is_some_and(|versions| {
            version.is_some_and(|v| !v.contains("://") && !versions.contains(v))
        });
        let failed = mismatch || (system == ISO && catalog.external.contains(system));
        if failed {
            self.warn(
                "unavailable-code-version",
                &format!("{path}.system"),
                format!(
                    "Cannot resolve {system} at version {}. Available versions {:?}.",
                    version.unwrap_or("unspecified"),
                    catalog.versions.get(system).cloned().unwrap_or_default()
                ),
            );
        }
        if (failed || !catalog.systems.contains(system))
            && system != LOINC
            && system != UCUM
            && (!path.contains(".jurisdiction[") || path.starts_with("Questionnaire."))
        {
            self.warn(
                "unavailable-code-system",
                &format!("{path}.system"),
                format!("No local definition for {system}. Code membership is unknown."),
            );
        }
        if system == LOINC && !element.ends_with(".coding") && !element.contains(".coding.") {
            self.offline(path, system, code);
        }
        if system.starts_with("urn:oid:") && catalog.external.contains(system) {
            self.hint(
                "external-coding",
                path,
                format!("{system} has no local concept list."),
            );
            if !failed {
                self.no_content(path, system);
            }
        }
        if system == UCUM && v.get("value").is_some() && !element.ends_with("Duration") {
            let rows = profile
                .and_then(|p| p.pointer("/snapshot/element"))
                .and_then(Value::as_array);
            let binding = |key: &str| {
                rows.into_iter()
                    .flatten()
                    .any(|e| e["path"] == key && e["binding"]["valueSet"].is_string())
            };
            let bound = binding(element);
            if bound {
                self.no_content(path, system);
            }
            if binding(&format!("{element}.code")) {
                self.no_content(&format!("{path}.code"), system);
            }
            if !bound
                || element.ends_with(".dose[x]")
                || (element == "Observation.value[x]" && self.vital)
            {
                self.offline(path, system, code);
            }
            if code.contains('{') && code.contains('}') {
                self.warn(
                    "ucum-annotation",
                    path,
                    format!("UCUM annotations in {code} are ignored when comparing units."),
                );
            }
        }
    }

    fn concept(&mut self, v: &Value, profile: Option<&Value>, element: &str, path: &str) {
        let codes = &v["coding"];
        if let Some(vs) = self.catalog.core_bindings.get(element)
            && rows(codes).all(|c| {
                c["system"]
                    .as_str()
                    .is_some_and(|s| !self.catalog.systems.contains(s))
            })
        {
            self.hint(
                "preferred-binding",
                path,
                format!("No locally recognised coding for {vs}."),
            );
        }
        if rows(codes).any(|c| {
            c["system"]
                .as_str()
                .is_some_and(|s| self.catalog.systems.contains(s))
        }) {
            for (i, c) in rows(codes).enumerate() {
                if let Some(s) = c["system"].as_str()
                    && !self.catalog.systems.contains(s)
                {
                    self.warn(
                        "unchecked-sibling-code",
                        &format!("{path}.coding[{i}].system"),
                        format!("Other codings are known, but {s} cannot be checked."),
                    );
                }
            }
        }
        if let Some(b) = binding(profile, element)
            && let Some(vs) = b["valueSet"].as_str()
        {
            let external = rows(codes).any(|c| {
                c["system"]
                    .as_str()
                    .is_some_and(|s| self.catalog.external.contains(s))
            });
            if external
                && !self.catalog.confirmed_coding(vs, codes)
                && !element.ends_with(".jurisdiction")
                && !(element.ends_with(".value[x]")
                    && rows(codes).any(|c| {
                        c["system"].as_str().is_some_and(|system| {
                            self.catalog
                                .release(b, system)
                                .is_some_and(|v| !v.contains("://"))
                        })
                    }))
                && (b["strength"] == "extensible"
                    || b["strength"] == "required" && element.ends_with(".type"))
            {
                self.hint(
                    "unconfirmed-binding",
                    path,
                    format!("Could not fully verify the coding against {vs} offline."),
                );
            }
            if b["strength"] == "preferred"
                && let Some(id) = vs
                    .split('|')
                    .next()
                    .and_then(|s| s.strip_prefix("http://hl7.org/fhir/ValueSet/"))
            {
                if let Some(first) = codes.get(0).and_then(|c| c["system"].as_str())
                    && !self.catalog.systems.contains(first)
                {
                    self.hint(
                        "preferred-binding",
                        path,
                        format!("Cannot confirm membership in {vs}."),
                    );
                }
                let expected = format!("http://terminology.hl7.org/CodeSystem/{id}");
                if self.catalog.systems.contains(&expected)
                    && !rows(codes).any(|c| c["system"] == expected)
                {
                    self.hint(
                        "preferred-binding",
                        path,
                        format!("No coding uses the preferred system {expected}."),
                    );
                }
            }
        }
        if self.vital
            && matches!(element, "Observation.code" | "Observation.component.code")
            && rows(codes).any(|c| c["system"] == LOINC)
        {
            self.hint(
                "unconfirmed-binding",
                path,
                "Cannot confirm the core vital signs binding without terminology services.".into(),
            );
        }
    }
    fn walk(&mut self, v: &Value, path: &str, element: &str, profile: Option<&Value>) {
        let Some(map) = v.as_object() else { return };
        if let (Some(system), Some(code)) = (v["system"].as_str(), v["code"].as_str()) {
            self.coding(v, path, system, code, profile, element);
        }
        if path.ends_with(']')
            && let Some(sd) = profile
            && crate::publication::unmatched_slice(sd, element, v, &self.catalog.external)
            && let (Some(url), Some(ver)) = (sd["url"].as_str(), sd["version"].as_str())
        {
            self.hint(
                "open-slice",
                path,
                format!(
                    "This element does not match any known slice defined in the profile {url}|{ver}"
                ),
            );
        }
        if v["resourceType"] == "Observation" {
            self.vital = rows(&v["code"]["coding"]).any(|c| {
                c["system"] == LOINC
                    && c["code"]
                        .as_str()
                        .is_some_and(|c| self.catalog.vital_codes.contains(c))
            });
        }
        if let Some(status) = v.pointer("/text/status").and_then(Value::as_str)
            && status != "generated"
            && let Some(b) = binding(profile, &format!("{element}.text.status"))
            && let Some(vs) = b["valueSet"]
                .as_str()
                .and_then(|url| self.catalog.sets.get(url))
            && vs["status"] == "active"
            && let Some(system) = vs
                .pointer("/compose/include/0/system")
                .and_then(Value::as_str)
            && self
                .catalog
                .statuses
                .get(system)
                .is_some_and(|s| s == "draft")
        {
            self.hint(
                "draft-code-system",
                &format!("{path}.text.status"),
                format!("Active binding refers to draft CodeSystem {system}."),
            );
        }
        if element == "DocumentReference.content.format"
            && let Some(s) = v["system"].as_str()
            && let Some(code) = v["code"].as_str()
            && !self.catalog.format_systems.is_empty()
            && !self.catalog.format_systems.contains(s)
            && (path.contains(".entry[") || !self.catalog.deprecated.contains(&(s, code)))
        {
            self.hint(
                "format-binding",
                path,
                format!("The format system {s} is outside the R4 document format value set."),
            );
        }
        if v["coding"].is_array() {
            self.concept(v, profile, element, path);
        }
        if element.ends_with(".address")
            && let Some(state) = v["state"].as_str()
            && let Some(vs) =
                binding(profile, &format!("{element}.state")).and_then(|b| b["valueSet"].as_str())
            && let Some(set) = self.catalog.sets.get(vs)
            && set
                .pointer("/compose/include/0/system")
                .and_then(Value::as_str)
                .is_some_and(|s| !self.catalog.systems.contains(s))
        {
            self.warn(
                "state-system",
                &format!("{path}.state"),
                format!(
                    "Cannot infer the code system for {state} from the local address state binding."
                ),
            );
        }
        if let Some(system) = v["system"]
            .as_str()
            .filter(|_| element.ends_with(".identifier"))
            && external_url(system)
            && !self.catalog.systems.contains(system)
        {
            self.unresolved(&format!("{path}.system"), system);
        }
        if let Some(url) = v["url"].as_str() {
            if element.ends_with(".attachment")
                && !url.starts_with("http")
                && !url.starts_with("urn:")
            {
                self.unresolved(&format!("{path}.url"), url);
            }
            if element.ends_with(".presentedForm")
                && url.starts_with("http")
                && !v["data"].is_string()
            {
                self.warn(
                    "attachment-unchecked",
                    path,
                    format!("Cannot fetch attachment {url} offline."),
                );
            }
            if element == "Bundle.link" && external_url(url) {
                self.unresolved(&format!("{path}.url"), url);
            }
        }
        if let Some(uri) = v["valueUri"].as_str()
            && (element.ends_with(".extension") || element == "Extension")
            && (external_url(uri) || !uri.contains(':'))
        {
            self.unresolved(&format!("{path}.value.ofType(uri)"), uri);
        }
        if element.ends_with(".timing.repeat")
            && v["periodUnit"].is_string()
            && self.catalog.external.contains(UCUM)
        {
            self.no_content(&format!("{path}.periodUnit"), UCUM);
        }
        for (k, child) in map {
            if matches!(
                k.as_str(),
                "text" | "snapshot" | "differential" | "compose" | "definition" | "mapping"
            ) {
                continue;
            }
            let mut part = k.trim_start_matches('_').to_owned();
            let mut field = k.clone();
            for base in ["value", "dose", "medication"] {
                if k == "doseAndRate" {
                    break;
                }
                if let Some(t) = k
                    .strip_prefix(base)
                    .filter(|s| s.starts_with(char::is_uppercase))
                {
                    part = format!("{base}.ofType({t})");
                    field = format!("{base}[x]");
                }
            }
            let children = child
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_else(|| std::slice::from_ref(child));
            for (i, item) in children.iter().enumerate() {
                let mut p = format!("{path}.{part}");
                if child.is_array() {
                    p.push_str(&format!("[{i}]"));
                }
                if matches!(
                    k.as_str(),
                    "payloadMimeType" | "contentType" | "patchFormat"
                ) && item.as_str().is_some_and(|s| s.contains('/'))
                {
                    self.hint(
                        "offline-mime",
                        &p,
                        format!(
                            "Unable to validate media type {item} without terminology services."
                        ),
                    );
                }
                if let Some(kind) = item["resourceType"].as_str() {
                    if let Some(id) = item["id"].as_str() {
                        p.push_str(&format!("/*{kind}/{id}*/"));
                    }
                    self.walk(item, &p, kind, self.catalog.profile(item));
                } else if k == "extension"
                    && let Some(url) = item["url"].as_str()
                    && let Some(&sd) = self.catalog.profiles.get(url)
                {
                    self.walk(item, &p, "Extension", Some(sd));
                } else if k == "extension"
                    && element == "Extension"
                    && let Some(name) = item["url"].as_str()
                {
                    self.walk(item, &p, &format!("Extension.extension:{name}"), profile);
                } else if item.is_object() {
                    self.walk(item, &p, &format!("{element}.{field}"), profile);
                }
            }
        }
    }
}

fn external_url(s: &str) -> bool {
    let Some(host) = url::Url::parse(s)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
    else {
        return false;
    };
    ![
        "example.org",
        "example.com",
        "example.net",
        "acme.org",
        "hl7.org",
        "fhir.org",
    ]
    .iter()
    .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
}

impl<'a> Catalog<'a> {
    fn profile(&self, v: &Value) -> Option<&'a Value> {
        let key = v.pointer("/meta/profile/0")?.as_str()?.split('|').next()?;
        self.profiles.get(key).copied()
    }
}

pub fn check(p: &mut Project, deps: &[Resource], cache: &Path) -> Result<()> {
    let mut c = Catalog {
        pinning: rows(&p.guide["definition"]["parameter"])
            .any(|e| e["code"] == "pin-canonicals" && e["value"] == "pin-multiples"),
        ..Default::default()
    };
    let vital =
        cache.join("hl7.fhir.r4.core#4.0.1/package/ValueSet-observation-vitalsignresult.json");
    if vital.is_file() && !vital.is_symlink() {
        for include in rows(&read_json(&vital)?["compose"]["include"]) {
            if include["system"] == LOINC {
                c.vital_codes.extend(
                    rows(&include["concept"]).filter_map(|c| c["code"].as_str().map(str::to_owned)),
                );
            }
        }
    }
    let core = cache.join("hl7.fhir.r4.core#4.0.1/package");
    for file in [
        "CodeSystem-narrative-status.json",
        "ValueSet-formatcodes.json",
        "StructureDefinition-PractitionerRole.json",
    ] {
        let path = core.join(file);
        if !path.is_file() || path.is_symlink() {
            continue;
        }
        let def = read_json(&path)?;
        if let (Some(url), Some(status)) = (def["url"].as_str(), def["status"].as_str()) {
            c.statuses.insert(url.into(), status.into());
        }
        for inc in rows(&def["compose"]["include"]) {
            if let Some(system) = inc["system"].as_str() {
                c.format_systems.insert(system.to_owned());
            }
        }
        for e in rows(&def["snapshot"]["element"]) {
            if e["binding"]["strength"] == "preferred"
                && let (Some(id), Some(vs)) = (e["id"].as_str(), e["binding"]["valueSet"].as_str())
            {
                c.core_bindings.insert(id.into(), vs.into());
            }
        }
    }
    let mut packages = p.report.dependencies.clone();
    for pkg in [
        "hl7.fhir.r4.core#4.0.1",
        "hl7.terminology.r4#7.6.0",
        "hl7.fhir.uv.extensions.r4#5.4.1",
    ] {
        if !packages
            .iter()
            .any(|id| id.split_once('#').map(|(n, _)| n) == pkg.split_once('#').map(|(n, _)| n))
        {
            packages.push(pkg.to_owned());
        }
    }
    let mut seen = BTreeSet::new();
    while let Some(pkg) = packages.pop() {
        if !seen.insert(pkg.clone()) {
            continue;
        }
        let Some((name, version)) = pkg.split_once('#') else {
            continue;
        };
        if !crate::package::token(name) || !crate::package::token(version) {
            continue;
        }
        let dir = cache.join(&pkg).join("package");
        let manifest = dir.join("package.json");
        if !manifest.is_file() || !manifest.canonicalize()?.starts_with(dir.canonicalize()?) {
            continue;
        }
        let data = read_json(&manifest)?;
        if data["name"] != name || data["version"] != version {
            continue;
        }
        if let Some(dependencies) = data["dependencies"].as_object() {
            for (n, v) in dependencies {
                if let Some(v) = v.as_str() {
                    packages.push(format!("{n}#{v}"));
                }
            }
        }
        c.index(cache, &pkg)?;
    }
    for r in deps.iter().chain(p.resources.values()) {
        let v = &r.data;
        let Some(url) = v["url"].as_str() else {
            continue;
        };
        match v["resourceType"].as_str() {
            Some("StructureDefinition") => {
                c.profiles.insert(url, v);
                if v["type"] == "Extension"
                    && let Some(status) = v["status"].as_str()
                {
                    c.statuses.insert(url.to_owned(), status.to_owned());
                }
            }
            Some("CodeSystem") => {
                c.systems.insert(url.into());
                if v["content"] == "complete" {
                    c.external.remove(url);
                    deprecated(url, v, &mut c.deprecated);
                }
            }
            Some("ValueSet") => {
                c.sets.insert(url, v);
            }
            _ => {}
        }
    }
    let mut reported_extensions = BTreeSet::new();
    let mut inputs: Vec<_> = p
        .resources
        .values()
        .map(|r| (&r.file, &r.data))
        .chain(std::iter::once((&p.report.guide, &p.guide)))
        .collect();
    // Assign guide-wide notices to the first use in source file order.
    inputs.sort_by_key(|(file, _)| *file);
    for (file, v) in inputs {
        let mut checks = Checks {
            catalog: &c,
            file,
            issues: &mut p.report.issues,
            reported_extensions: &mut reported_extensions,
            vital: false,
        };
        let kind = v["resourceType"].as_str().unwrap_or_default();
        checks.definition(v);
        checks.walk(v, kind, kind, c.profile(v));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn legacy_code_system_index_uses_local_content() {
        let cache = tempfile::tempdir().unwrap();
        let dir = cache.path().join("sample#1/package");
        std::fs::create_dir_all(&dir).unwrap();
        let index = json!({"index-version":1,"files":[{"filename":"CodeSystem-test.json","resourceType":"CodeSystem","url":"urn:sample","version":"1"}]}).to_string();
        std::fs::write(dir.join(".index.json"), &index).unwrap();
        std::fs::write(
            dir.join("CodeSystem-test.json"),
            json!({"resourceType":"CodeSystem","url":"urn:sample","content":"not-present"})
                .to_string(),
        )
        .unwrap();
        let mut c = Catalog::default();
        c.index(cache.path(), "sample#1").unwrap();
        assert!(c.external.contains("urn:sample"));
        assert_eq!(
            std::fs::read_to_string(dir.join(".index.json")).unwrap(),
            index
        );
    }

    #[test]
    fn expansion_checks_url_version_code_and_display() {
        let vs = json!({"version":"2","expansion":{"contains":[
            {"system":"urn:test","code":"a","version":"5","display":"Alpha"}
        ]}});
        let mut c = Catalog::default();
        c.sets.insert("urn:vs", &vs);
        let codes = json!([{"system":"urn:other","code":"x"},{"system":"urn:test","code":"a","version":"5"}]);
        assert!(c.confirmed_coding("urn:vs|2", &codes));
        assert!(!c.confirmed_coding("urn:vs|1", &codes));
        for changed in [
            json!({"system":"urn:test","code":"a","display":"Beta"}),
            json!({"system":"urn:test","code":"a","version":"4"}),
            json!({"system":"urn:other","code":"a"}),
        ] {
            assert!(!c.confirmed_coding("urn:vs", &json!([changed])));
        }
    }

    #[test]
    fn transitive_value_set_release_handles_cycles() {
        let mut c = Catalog::default();
        let a = json!({"compose":{"include":[{"valueSet":["urn:b"]}]}});
        let b = json!({"compose":{"include":[{"valueSet":["urn:a"]},{"system":"urn:s","version":"3"}]}});
        c.sets.extend([("urn:a", &a), ("urn:b", &b)]);
        let binding = json!({"valueSet":"urn:a"});
        assert_eq!(c.release(&binding, "urn:s"), Some("3"));
        assert_eq!(c.release(&binding, "urn:other"), None);
    }
}
