//! Resolve references using the current guide and known terminology providers.
//! Never turn an arbitrary string in an example into a clickable URL.
use super::*;
use crate::project::read_json;
use std::{collections::BTreeMap, path::Path};

#[derive(Default)]
pub(crate) struct Links {
    pub(super) local: BTreeMap<String, String>,
    concepts: BTreeMap<(String, String), String>,
    systems: BTreeMap<String, String>,
    naming_systems: BTreeMap<String, String>,
    terminology_base: String,
    system_bases: BTreeMap<String, String>,
    pub(super) definitions: BTreeMap<(String, String), (String, String)>,
    pub(super) template_types: BTreeSet<String>,
}
fn safe(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
}
pub(super) fn anchor(path: &str, body: &str) -> String {
    format!(
        "<a href=\"{}\">{body}</a>",
        html_escape::encode_double_quoted_attribute(path)
    )
}
pub(crate) fn external(key: &str) -> Option<String> {
    if let Some(list) = key
        .strip_prefix("http://loinc.org/vs/")
        .filter(|s| s.starts_with("LL") && safe(s))
    {
        return Some(format!("https://loinc.org/{list}/"));
    }
    if let Some(id) = key.strip_prefix("http://cts.nlm.nih.gov/fhir/ValueSet/")
        && safe(id)
    {
        return Some(format!("https://vsac.nlm.nih.gov/valueset/{id}/expansion"));
    }
    if let Some(id) = key.strip_prefix("http://hl7.org/fhir/ValueSet/")
        && safe(id)
    {
        return Some(format!("http://hl7.org/fhir/R4/valueset-{id}.html"));
    }
    match key {
        "http://snomed.info/sct" => Some("http://www.snomed.org/".into()),
        "http://loinc.org" => Some("https://loinc.org/".into()),
        _ => None,
    }
}
impl Links {
    pub(crate) fn index(p: &Project, cache: &Path) -> Self {
        let mut links = Self::default();
        if let Some(url) = p.guide["url"].as_str() {
            links.local.insert(url.into(), "index.html".into());
        }
        for r in p.resources.values() {
            let t = r.data["resourceType"].as_str().unwrap_or_default();
            let id = r.data["id"].as_str().unwrap_or_default();
            if !safe(t) || !safe(id) {
                continue;
            }
            let page = format!("{t}-{id}.html");
            links.local.insert(format!("{t}/{id}"), page.clone());
            if let Some(url) = r.data["url"].as_str() {
                if t == "CodeSystem" {
                    for c in r.data["concept"].as_array().into_iter().flatten() {
                        if let Some(code) = c["code"].as_str().filter(|c| safe(c))
                            && (r.data["text"].get("div").is_none()
                                || r.data["text"]["div"].as_str().is_some_and(|html| {
                                    html.contains(&format!("id=\"{id}-{code}\""))
                                }))
                        {
                            links
                                .concepts
                                .insert((url.into(), code.into()), format!("{page}#{id}-{code}"));
                        }
                    }
                }
                links.local.insert(url.into(), page);
            }
        }
        let version = p
            .report
            .dependencies
            .iter()
            .find_map(|key| key.strip_prefix("hl7.terminology.r4#"))
            .filter(|v| crate::package::token(v))
            .unwrap_or("5.0.0");
        let dir = cache.join(format!("hl7.terminology.r4#{version}/package"));
        links.terminology_base = format!("http://terminology.hl7.org/{version}");
        if let Ok(idx) = read_json(&dir.join(".index.json")) {
            for f in idx["files"].as_array().into_iter().flatten() {
                if f["resourceType"] == "CodeSystem"
                    && let (Some(url), Some(id)) = (f["url"].as_str(), f["id"].as_str())
                    && safe(id)
                {
                    links.systems.insert(url.into(), id.into());
                } else if f["resourceType"] == "NamingSystem"
                    && let Some(id) = f["id"].as_str().filter(|s| safe(s))
                {
                    // Resolve registered identifier namespaces using the selected
                    // terminology package. Never use the identifier as a URL.
                    let file = dir.join(format!("NamingSystem-{id}.json"));
                    if file.is_file()
                        && !file.is_symlink()
                        && let Ok(ns) = read_json(&file)
                        && ns["resourceType"] == "NamingSystem"
                        && ns["id"] == id
                    {
                        for uid in ns["uniqueId"].as_array().into_iter().flatten() {
                            if uid["type"] == "uri"
                                && uid["preferred"] == true
                                && let Some(urn) = uid["value"].as_str().filter(|s| {
                                    s.starts_with("urn:ietf:") || s.starts_with("urn:oid:")
                                })
                            {
                                links.naming_systems.insert(urn.into(), id.into());
                            }
                        }
                    }
                }
            }
        }
        links.load_definitions(p, &dir, cache);
        links
    }

    // Only read trusted package paths for explicitly enumerated codes.
    fn load_definitions(&mut self, p: &Project, tho: &Path, cache: &Path) {
        let mut wanted = BTreeMap::<&str, BTreeSet<&str>>::new();
        let liquid = cache.join("fhir2.base.template#1.1.1/liquid");
        for resource in p.resources.values() {
            let v = &resource.data;
            if let Some(kind) = v["resourceType"].as_str().filter(|s| safe(s))
                && liquid.join(format!("{kind}.liquid")).is_file()
            {
                self.template_types.insert(kind.to_owned());
            }
            if v["resourceType"] != "ValueSet" {
                continue;
            }
            for part in ["include", "exclude"] {
                for inc in v["compose"][part].as_array().into_iter().flatten() {
                    if let Some(url) = inc["system"].as_str()
                        && inc["version"].is_null()
                        && let Some(items) = inc["concept"].as_array()
                    {
                        wanted
                            .entry(url)
                            .or_default()
                            .extend(items.iter().filter_map(|c| c["code"].as_str()));
                    }
                }
            }
        }
        fn collect(data: &Value, system: &str, codes: &BTreeSet<&str>, links: &mut Links) {
            for c in data["concept"].as_array().into_iter().flatten() {
                if let Some(code) = c["code"].as_str().filter(|s| codes.contains(s)) {
                    let field = |name: &str| c[name].as_str().unwrap_or_default().to_owned();
                    links.definitions.insert(
                        (system.into(), code.into()),
                        (field("display"), field("definition")),
                    );
                }
                collect(c, system, codes, links);
            }
        }
        // The newest package can contain an older release of a particular
        // CodeSystem. For an unversioned enumeration compare resource versions
        // within the guide dependencies, never unrelated installed packages.
        let imports: BTreeSet<_> = p
            .report
            .dependencies
            .iter()
            .filter(|id| {
                id.split_once('#')
                    .is_some_and(|(n, v)| crate::package::token(n) && crate::package::token(v))
            })
            .filter_map(|id| {
                let manifest = cache.join(id).join("package/package.json");
                if manifest.is_symlink() {
                    return None;
                }
                let data = read_json(&manifest).ok()?;
                let v = data["dependencies"]["hl7.terminology.r4"].as_str()?;
                crate::messages::release(v).map(|_| v.to_owned())
            })
            .collect();
        for (system, codes) in wanted {
            let file = if let Some(id) = self.systems.get(system) {
                tho.join(format!("CodeSystem-{id}.json"))
            } else if let Some(id) = system
                .strip_prefix("http://hl7.org/fhir/")
                .filter(|s| safe(s))
            {
                cache.join(format!(
                    "hl7.fhir.r4.core#4.0.1/package/CodeSystem-{id}.json"
                ))
            } else {
                continue;
            };
            if file.is_file()
                && !file.is_symlink()
                && let Ok(mut cs) = read_json(&file)
                && cs["resourceType"] == "CodeSystem"
                && cs["url"] == system
                && cs["content"] == "complete"
            {
                if let Some(id) = self.systems.get(system) {
                    for ver in &imports {
                        let candidate = cache.join(format!(
                            "hl7.terminology.r4#{ver}/package/CodeSystem-{id}.json"
                        ));
                        if candidate != file
                            && candidate.is_file()
                            && !candidate.is_symlink()
                            && let Ok(other) = read_json(&candidate)
                            && other["url"] == system
                            && other["resourceType"] == "CodeSystem"
                            && other["content"] == "complete"
                            && let (Some(a), Some(b)) = (
                                cs["version"].as_str().and_then(crate::messages::release),
                                other["version"].as_str().and_then(crate::messages::release),
                            )
                            && b > a
                        {
                            self.system_bases
                                .insert(system.into(), format!("http://terminology.hl7.org/{ver}"));
                            cs = other;
                        }
                    }
                }
                collect(&cs, system, &codes, self);
            }
        }
    }

    pub(super) fn markdown(&self, raw: &str) -> String {
        static LOCAL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"\[([^\]\n]+)\]\(([a-zA-Z0-9._-]+\.html)(#[a-zA-Z0-9._:-]+)?\)")
                .unwrap()
        });
        let mut result = String::new();
        let mut offset = 0;
        for cap in LOCAL.captures_iter(raw) {
            if !self.local.values().any(|p| p == &cap[2]) {
                continue;
            }
            let m = cap.get(0).unwrap();
            result.push_str(&escape(&raw[offset..m.start()]));
            result.push_str(&anchor(
                &format!("{}{}", &cap[2], cap.get(3).map_or("", |x| x.as_str())),
                &escape(&cap[1]),
            ));
            offset = m.end();
        }
        result.push_str(&escape(&raw[offset..]));
        result
    }
    fn system_base(&self, key: &str) -> &str {
        self.system_bases.get(key).unwrap_or(&self.terminology_base)
    }
    pub(super) fn resolve(&self, value: &str) -> Option<String> {
        let key = value.split('|').next()?;
        self.local
            .get(key)
            .cloned()
            .or_else(|| external(key))
            .or_else(|| {
                self.systems
                    .get(key)
                    .map(|id| format!("{}/CodeSystem-{id}.html", self.system_base(key)))
            })
            .or_else(|| {
                self.naming_systems
                    .get(key)
                    .map(|id| format!("{}/NamingSystem-{id}.html", self.terminology_base))
            })
    }
    pub(super) fn concept_id(&self, system: &str, code: &str) -> Option<&str> {
        Some(
            self.concepts
                .get(&(system.into(), code.into()))?
                .split_once('#')?
                .1,
        )
    }
    pub(crate) fn code(&self, system: &str, code: &str) -> String {
        let label = escape(code);
        if !safe(code) {
            return label;
        }
        let path = match system {
            "http://loinc.org" => format!("https://loinc.org/{code}/"),
            "http://snomed.info/sct" => format!("http://snomed.info/id/{code}"),
            _ => {
                if let Some(target) = self.concepts.get(&(system.to_owned(), code.to_owned())) {
                    target.clone()
                } else if let Some(page) = self.local.get(system) {
                    page.clone()
                } else if let Some(id) = self.systems.get(system) {
                    format!(
                        "{}/CodeSystem-{id}.html#{id}-{code}",
                        self.system_base(system)
                    )
                } else {
                    return label;
                }
            }
        };
        anchor(&path, &label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preferred_oid_identifiers_link_to_the_selected_terminology_release() {
        let tmp = tempfile::tempdir().unwrap();
        let mut project = Project::load(Path::new("fixtures/r4")).unwrap();
        project.report.dependencies = vec!["hl7.terminology.r4#6.2.0".into()];
        let dir = tmp.path().join("hl7.terminology.r4#6.2.0/package");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(".index.json"),
            json!({"files":[{"resourceType":"NamingSystem","id":"lab"}]}).to_string(),
        )
        .unwrap();
        std::fs::write(
            dir.join("NamingSystem-lab.json"),
            json!({"resourceType":"NamingSystem","id":"lab","uniqueId":[
                {"type":"uri","value":"urn:oid:1.2.3","preferred":true},
                {"type":"uri","value":"urn:oid:1.2.4","preferred":false}
            ]})
            .to_string(),
        )
        .unwrap();
        let links = Links::index(&project, tmp.path());
        assert_eq!(
            links.resolve("urn:oid:1.2.3").as_deref(),
            Some("http://terminology.hl7.org/6.2.0/NamingSystem-lab.html")
        );
        assert!(links.resolve("urn:oid:1.2.4").is_none());
    }
    #[test]
    fn naming_system_is_a_fallback_for_identifiers() {
        let mut links = Links::default();
        let urn = "urn:ietf:bcp:47";
        links.naming_systems.insert(urn.into(), "language".into());
        assert_eq!(
            links.resolve(urn).as_deref(),
            Some("/NamingSystem-language.html")
        );
        links.systems.insert(urn.into(), "v3-ietf3066".into());
        assert_eq!(
            links.resolve(urn).as_deref(),
            Some("/CodeSystem-v3-ietf3066.html")
        );
    }
    #[test]
    fn only_known_targets_are_active() {
        let mut links = Links::default();
        links
            .local
            .insert("Patient/p".into(), "Patient-p.html".into());
        let mut v = json!({"resourceType":"Observation","subject":{"reference":"Patient/p"},"performer":[{"reference":"javascript:bad"}],"code":{"coding":[{"system":"http://loinc.org","code":"1234-5"}]}});
        links.generate_one(&mut v, &BTreeSet::new());
        let div = v["text"]["div"].as_str().unwrap();
        assert!(div.contains("href=\"Patient-p.html\""));
        assert!(div.contains("https://loinc.org/1234-5/"));
        assert!(!div.contains("href=\"javascript:"));
        assert!(!links.markdown("[bad](../private.html)").contains("<a"));
        assert!(
            links
                .markdown("[ok](Patient-p.html#summary)")
                .contains("href=\"Patient-p.html#summary\"")
        );
        assert!(external("http://cts.nlm.nih.gov/fhir/ValueSet/../../x").is_none());
    }
}
