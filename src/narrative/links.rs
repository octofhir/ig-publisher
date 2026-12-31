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
        if let Ok(idx) = read_json(&cache.join("hl7.terminology.r4#5.0.0/package/.index.json")) {
            for f in idx["files"].as_array().into_iter().flatten() {
                if f["resourceType"] == "CodeSystem"
                    && let (Some(url), Some(id)) = (f["url"].as_str(), f["id"].as_str())
                    && safe(id)
                {
                    links.systems.insert(url.into(), id.into());
                }
            }
        }
        links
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
    pub(super) fn resolve(&self, value: &str) -> Option<String> {
        let key = value.split('|').next()?;
        self.local
            .get(key)
            .cloned()
            .or_else(|| external(key))
            .or_else(|| {
                self.systems
                    .get(key)
                    .map(|id| format!("http://terminology.hl7.org/5.0.0/CodeSystem-{id}.html"))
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
                    format!("http://terminology.hl7.org/5.0.0/CodeSystem-{id}.html#{id}-{code}")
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
