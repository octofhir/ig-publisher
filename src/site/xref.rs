//! Reverse usage index. Only inspect FHIR fields that define relationships.
use super::*;
#[derive(Default)]
pub(super) struct Usages(BTreeMap<String, BTreeMap<&'static str, BTreeSet<String>>>);

impl Usages {
    pub(super) fn new(jobs: &[Job]) -> Self {
        let mut index = Self::default();
        for job in jobs {
            let v = job.v;
            let title = v["title"]
                .as_str()
                .or_else(|| v["name"].as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{}/{}", s(&v["resourceType"]), s(&v["id"])));
            let item = format!("<a href=\"{}.html\">{}</a>", job.stem, esc(&title));
            let mut add = |val: &Value, label: &'static str| {
                let key = s(val).split('|').next().unwrap_or_default();
                if !key.is_empty() && (v["url"] != key || label == "Refer to this Profile") {
                    index
                        .0
                        .entry(key.to_owned())
                        .or_default()
                        .entry(label)
                        .or_default()
                        .insert(item.clone());
                }
            };
            for url in rows(&v["meta"]["profile"]) {
                add(url, "Examples for this Profile")
            }
            match s(&v["resourceType"]) {
                "StructureDefinition" => {
                    add(&v["baseDefinition"], "Derived from this Profile");
                    for e in rows(&v["differential"]["element"]) {
                        for t in rows(&e["type"]) {
                            for url in rows(&t["profile"]) {
                                add(
                                    url,
                                    if t["code"] == "Extension" {
                                        "Use this Extension"
                                    } else if jobs.iter().any(|j| {
                                        j.v["url"] == s(url).split('|').next().unwrap_or_default()
                                            && j.v["kind"] == "complex-type"
                                    }) {
                                        "Use this DataType Profile"
                                    } else {
                                        "Use this Profile"
                                    },
                                );
                            }
                            for url in rows(&t["targetProfile"]) {
                                add(url, "Refer to this Profile")
                            }
                        }
                        add(&e["binding"]["valueSet"], "Binding");
                    }
                }
                "CapabilityStatement" => {
                    for res in rows(&v["rest"]).flat_map(|x| rows(&x["resource"])) {
                        for url in
                            std::iter::once(&res["profile"]).chain(rows(&res["supportedProfile"]))
                        {
                            add(url, "CapabilityStatements using this Profile")
                        }
                    }
                }
                "ValueSet" => {
                    for (field, role) in
                        [("include", "Included into"), ("exclude", "Excluded from")]
                    {
                        for group in rows(&v["compose"][field]) {
                            add(&group["system"], "Code system");
                            for url in rows(&group["valueSet"]) {
                                add(url, role);
                            }
                        }
                    }
                }
                _ => {}
            }
            visit_extensions(v, &mut |url| add(url, "Examples for this Extension"));
        }
        index
    }
    pub(super) fn render(&self, v: &Value) -> String {
        let Some(groups) = self.0.get(s(&v["url"])) else {
            return String::new();
        };
        let profile = v["resourceType"] == "StructureDefinition";
        let mut result = String::new();
        if profile {
            result.push_str("<p><b>Usages:</b></p>")
        }
        result.push_str("<ul>");
        for (kind, links) in groups {
            if profile || matches!(*kind, "Included into" | "Excluded from") {
                result.push_str(&format!(
                    "<li>{kind}: {}</li>",
                    links
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            } else {
                for link in links {
                    result.push_str(&format!("<li>{link}</li>"))
                }
            }
        }
        result.push_str("</ul>");
        result
    }
}
fn visit_extensions(v: &Value, visit: &mut impl FnMut(&Value)) {
    match v {
        Value::Array(a) => {
            for x in a {
                visit_extensions(x, visit)
            }
        }
        Value::Object(m) => {
            for (key, x) in m {
                if matches!(key.as_str(), "extension" | "modifierExtension") {
                    for ext in rows(x) {
                        visit(&ext["url"])
                    }
                }
                if key != "text" {
                    visit_extensions(x, visit)
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roles_come_from_typed_fields_including_recursive_references() {
        let profile = json!({"resourceType":"StructureDefinition","url":"urn:profile","title":"A & B",
        "differential":{"element":[{"type":[{"targetProfile":["urn:profile|1.2"]}]}]}});
        let example = json!({"resourceType":"Patient","id":"p","meta":{"profile":["urn:profile|1.2"]},"note":"urn:unrelated","extension":[{"url":"urn:ext"}]});
        let dependencies = Dependencies::new(&json!({}), Path::new("."));
        let jobs = [
            Job {
                dependencies: &dependencies,
                v: &profile,
                stem: "StructureDefinition-x".into(),
                example: false,
                pages: vec![],
            },
            Job {
                dependencies: &dependencies,
                v: &example,
                stem: "Patient-p".into(),
                example: true,
                pages: vec![],
            },
        ];
        let index = Usages::new(&jobs);
        let html = index.render(&profile);
        assert!(html.contains("A &amp; B") && html.contains("Patient-p.html"));
        assert!(
            index
                .render(&json!({"url":"urn:ext"}))
                .contains("Patient-p.html")
        );
        assert!(index.render(&json!({"url":"urn:unrelated"})).is_empty());
    }
}
