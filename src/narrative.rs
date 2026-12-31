//! Native R4 XHTML. Render escaped values and link known resources.
mod links;
use crate::project::Project;
pub(crate) use links::Links;
use links::anchor;
pub(crate) use links::external;
use serde_json::{Value, json};
use std::{collections::BTreeSet, fmt::Write};

pub fn generate(p: &mut Project, cache: &std::path::Path) -> BTreeSet<String> {
    let links = Links::index(p, cache);
    let mut generated = BTreeSet::new();
    let exclusions = p
        .guide
        .pointer("/definition/parameter")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|p| p["code"] == "no-narrative")
        .filter_map(|p| p["value"].as_str().map(str::to_owned))
        .collect();
    links.generate_one(&mut p.guide, &exclusions);
    for (key, r) in &mut p.resources {
        let needs_narrative = !r.data["text"]["div"].is_string();
        links.generate_one(&mut r.data, &exclusions);
        if needs_narrative && r.data["text"]["div"].is_string() {
            generated.insert(key.clone());
        }
    }
    generated
}

fn escape(s: &str) -> String {
    let clean = s
        .chars()
        .filter(|&c| {
            matches!(c, '\t' | '\n' | '\r') || c >= ' ' && c != '\u{fffe}' && c != '\u{ffff}'
        })
        .collect::<String>();
    html_escape::encode_text(&clean).into_owned()
}

fn label(key: &str) -> String {
    let mut result = String::new();
    for (i, c) in key.chars().enumerate() {
        if i == 0 {
            result.push(c.to_ascii_uppercase());
        } else if c.is_ascii_uppercase() {
            result.push(' ');
            result.push(c.to_ascii_lowercase());
        } else {
            result.push(c);
        }
    }
    escape(&result)
}

impl Links {
    fn generate_one(&self, resource: &mut Value, skip: &BTreeSet<String>) {
        let Some(kind) = resource["resourceType"].as_str() else {
            return;
        };
        let id = resource["id"].as_str().unwrap_or_default();
        if skip.contains("*/*")
            || skip.contains(&format!("{kind}/*"))
            || skip.contains(&format!("{kind}/{id}"))
        {
            return;
        }
        if kind == "Bundle" {
            for entry in resource
                .get_mut("entry")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                if let Some(child) = entry.get_mut("resource") {
                    self.generate_one(child, skip);
                }
            }
            return;
        }
        if matches!(kind, "Binary" | "Parameters") {
            return;
        }
        // Authored XHTML and invalid non-generated narratives must still reach validation.
        if let Some(text) = resource.get("text")
            && (text["status"] != "generated" || text.get("div").is_some())
        {
            return;
        }
        let mut html = String::from(r#"<div xmlns="http://www.w3.org/1999/xhtml">"#);
        let title = resource["title"]
            .as_str()
            .or_else(|| resource["name"].as_str())
            .unwrap_or(id);
        write!(html, "<h2>{} {}</h2>", escape(kind), escape(title)).unwrap();
        if title != id && !id.is_empty() {
            write!(html, "<p>{}</p>", escape(id)).unwrap();
        }
        let mut uses_extensions = false;
        self.fields(resource, &mut html, &mut uses_extensions, true);
        // R4 uses renderer-specific status. Publication metadata and
        // extensions on nested datatypes do not alone select "extensions".
        let uses_extensions = resource["modifierExtension"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
            || self.template_types.contains(kind)
            || match kind {
                "StructureDefinition" => true,
                "ValueSet" => uses_extensions,
                "CodeSystem"
                | "ImplementationGuide"
                | "OperationDefinition"
                | "SearchParameter"
                | "ConceptMap"
                | "Patient" => false,
                _ => resource["extension"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty()),
            };
        html.push_str("</div>");
        resource["text"]["status"] = json!(if uses_extensions {
            "extensions"
        } else {
            "generated"
        });
        resource["text"]["div"] = json!(html);
    }

    fn fields(&self, v: &Value, out: &mut String, ext: &mut bool, root: bool) {
        let Some(map) = v.as_object() else { return };
        let mut keys = map
            .keys()
            .filter(|k| {
                !(root
                    && matches!(
                        k.as_str(),
                        "resourceType"
                            | "id"
                            | "text"
                            | "snapshot"
                            | "mapping"
                            | "contained"
                            | "title"
                    ))
                    && !k.starts_with('_')
            })
            .collect::<Vec<_>>();
        const FIRST: [&str; 13] = [
            "status",
            "intent",
            "code",
            "subject",
            "patient",
            "name",
            "birthDate",
            "gender",
            "effectiveDateTime",
            "valueQuantity",
            "conclusion",
            "result",
            "description",
        ];
        keys.sort_by_key(|k| {
            FIRST
                .iter()
                .position(|field| field == k)
                .unwrap_or(FIRST.len())
        });
        if keys.is_empty() {
            return;
        }
        out.push_str("<table><tbody>");
        for k in keys {
            let value = &v[k];
            write!(out, "<tr><th>{}</th><td>", label(k)).unwrap();
            match k.as_str() {
                "data" | "valueBase64Binary" if value.is_string() => {
                    out.push_str("Binary content omitted")
                }
                "url" if root => self.render(value, out, ext),
                "comment" | "documentation" | "description" if value.is_string() => {
                    out.push_str(&self.markdown(value.as_str().unwrap()))
                }
                "div" if v["status"].is_string() => out.push_str("Embedded narrative"),
                "differential" if value["element"].is_array() => {
                    self.differential(&value["element"], out, ext)
                }
                "meta" if value.get("profile").is_some() => self.fields(value, out, ext, false),
                "extension" | "modifierExtension" => {
                    if k == "modifierExtension" {
                        out.push_str("<strong>Modifier</strong> ");
                    }
                    self.render(value, out, ext)
                }
                "reference"
                | "profile"
                | "targetProfile"
                | "supportedProfile"
                | "definition"
                | "valueSet"
                | "questionnaire"
                | "system"
                | "url"
                | "valueCanonical"
                | "sourceCanonical"
                | "targetCanonical"
                | "implementationGuide"
                | "source"
                | "target" => {
                    for (i, x) in value
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_else(|| std::slice::from_ref(value))
                        .iter()
                        .enumerate()
                    {
                        if i > 0 {
                            out.push_str(", ")
                        }
                        if let Some((raw, page)) = x
                            .as_str()
                            .and_then(|raw| self.resolve(raw).map(|page| (raw, page)))
                        {
                            out.push_str(&anchor(&page, &escape(raw)));
                        } else {
                            self.render(x, out, ext)
                        }
                    }
                }
                "concept" if v["resourceType"] == "CodeSystem" && value.is_array() => {
                    for c in value.as_array().unwrap() {
                        if let Some(id) = self.concept_id(
                            v["url"].as_str().unwrap_or_default(),
                            c["code"].as_str().unwrap_or_default(),
                        ) {
                            write!(out, "<div id=\"{id}\">").unwrap();
                        } else {
                            out.push_str("<div>");
                        }
                        self.render(c, out, ext);
                        out.push_str("</div>");
                    }
                }
                "concept" if v["system"].is_string() && value.is_array() => {
                    out.push_str("<ul>");
                    for c in value.as_array().unwrap() {
                        let code = self.code(
                            v["system"].as_str().unwrap(),
                            c["code"].as_str().unwrap_or_default(),
                        );
                        let definition = v["version"]
                            .is_null()
                            .then(|| {
                                self.definitions.get(&(
                                    v["system"].as_str().unwrap().into(),
                                    c["code"].as_str().unwrap_or_default().into(),
                                ))
                            })
                            .flatten();
                        *ext |= definition.is_some();
                        let display = c["display"]
                            .as_str()
                            .or_else(|| definition.map(|d| d.0.as_str()))
                            .unwrap_or_default();
                        let description = c["definition"]
                            .as_str()
                            .or_else(|| definition.map(|d| d.1.as_str()))
                            .unwrap_or_default();
                        write!(
                            out,
                            "<li>{code} {} {}</li>",
                            escape(display),
                            escape(description)
                        )
                        .unwrap();
                    }
                    out.push_str("</ul>");
                }
                _ => self.render(value, out, ext),
            }
            out.push_str("</td></tr>");
        }
        out.push_str("</tbody></table>");
    }

    fn render(&self, v: &Value, out: &mut String, ext: &mut bool) {
        match v {
            Value::Array(items) if items.len() == 1 => self.render(&items[0], out, ext),
            Value::Array(items) => {
                out.push_str("<ul>");
                for item in items {
                    out.push_str("<li>");
                    self.render(item, out, ext);
                    out.push_str("</li>");
                }
                out.push_str("</ul>");
            }
            Value::Object(o)
                if o.contains_key("reference")
                    && o.keys()
                        .all(|k| matches!(k.as_str(), "reference" | "display" | "type")) =>
            {
                if let Some(display) = v["display"].as_str() {
                    write!(out, "{} ", escape(display)).unwrap();
                }
                let r = v["reference"].as_str().unwrap_or_default();
                let body = format!("<code>{}</code>", escape(r));
                if let Some(path) = self.resolve(r) {
                    out.push_str(&anchor(&path, &body))
                } else {
                    out.push_str(&body)
                }
            }
            Value::Object(o)
                if v["code"].is_string()
                    && o.keys().all(|k| {
                        matches!(k.as_str(), "code" | "display" | "system" | "version")
                    }) =>
            {
                for key in ["display", "system", "version", "code"] {
                    if let Some(s) = v[key].as_str() {
                        let body = if key == "code" {
                            self.code(v["system"].as_str().unwrap_or_default(), s)
                        } else if key == "system"
                            && let Some(url) = self.resolve(s)
                        {
                            anchor(&url, &escape(s))
                        } else {
                            escape(s)
                        };
                        write!(out, "{body} ").unwrap();
                    }
                }
            }
            Value::Object(o)
                if v["value"].is_number()
                    && o.keys().all(|k| {
                        matches!(
                            k.as_str(),
                            "comparator" | "value" | "unit" | "code" | "system"
                        )
                    }) =>
            {
                let unit = escape(
                    v["unit"]
                        .as_str()
                        .or_else(|| v["code"].as_str())
                        .unwrap_or_default(),
                );
                let linked = v["system"]
                    .as_str()
                    .and_then(|system| self.resolve(system))
                    .filter(|_| !unit.is_empty())
                    .map(|page| anchor(&page, &unit))
                    .unwrap_or(unit);
                write!(
                    out,
                    "<strong>{}{} {linked}</strong>",
                    escape(v["comparator"].as_str().unwrap_or_default()),
                    v["value"]
                )
                .unwrap();
            }
            Value::Object(_) => self.fields(v, out, ext, false),
            Value::String(s) => out.push_str(&escape(s)),
            Value::Null => {}
            _ => out.push_str(&v.to_string()),
        }
    }

    fn differential(&self, rows: &Value, out: &mut String, ext: &mut bool) {
        out.push_str("<table><thead><tr><th>Element</th><th>Cardinality</th><th>Constraints</th></tr></thead><tbody>");
        for row in rows.as_array().unwrap() {
            let id = row["id"].as_str().unwrap_or_default();
            write!(out, "<tr><td><code>{}</code></td><td>", escape(id)).unwrap();
            if row.get("min").is_some() || row.get("max").is_some() {
                self.render(&row["min"], out, ext);
                out.push_str("..");
                self.render(&row["max"], out, ext);
            }
            out.push_str("</td><td>");
            let mut rules = row.clone();
            if let Some(map) = rules.as_object_mut() {
                map.retain(|k, _| !matches!(k.as_str(), "id" | "path" | "min" | "max" | "mapping"));
            }
            self.fields(&rules, out, ext, false);
            out.push_str("</td></tr>");
        }
        out.push_str("</tbody></table>");
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrative_status_uses_resolved_concepts_and_preserves_authored_display() {
        let mut links = Links::default();
        links.definitions.insert(
            ("urn:cs".into(), "a".into()),
            ("A".into(), "Local <definition>".into()),
        );
        let mut v = json!({"resourceType":"ValueSet","id":"vs","extension":[{"url":"urn:metadata"}],"compose":{"include":[{"system":"urn:cs","concept":[{"code":"a","display":"Override"}]}]}});
        let mut plain = v.clone();
        Links::default().generate_one(&mut plain, &BTreeSet::new());
        assert_eq!(plain["text"]["status"], "generated");
        links.generate_one(&mut v, &BTreeSet::new());
        assert_eq!(v["text"]["status"], "extensions");
        assert!(
            v["text"]["div"]
                .as_str()
                .unwrap()
                .contains("Override Local &lt;definition&gt;")
        );
    }
    #[test]
    fn generated_stub_gets_safe_xhtml_before_validation() {
        let mut resource = json!({
            "resourceType":"Observation","id":"lab","text":{"status":"generated"},
            "code":{"text":"A & B <script>\u{1}"},
            "subject":{"reference":"Patient/p","display":"P <1>"},
            "valueQuantity":{"comparator":"<","value":5,"unit":"mg/dL"},
            "modifierExtension":[{"url":"urn:test","valueBoolean":true}]
        });
        Links::default().generate_one(&mut resource, &BTreeSet::new());
        let div = resource["text"]["div"].as_str().unwrap();
        assert!(div.starts_with(r#"<div xmlns="http://www.w3.org/1999/xhtml">"#));
        assert!(div.contains("A &amp; B &lt;script&gt;"));
        assert!(div.contains("P &lt;1&gt; <code>Patient/p</code>"));
        assert!(div.contains("&lt;5 mg/dL"));
        assert!(div.contains("<strong>Modifier</strong>"));
        assert!(!div.contains('\u{1}'));
        assert_eq!(resource["text"]["status"], "extensions");
    }

    #[test]
    fn respect_authored_text_and_report_invalid_narratives_unchanged() {
        for text in [
            json!({"status":"additional","div":"<div>authored</div>"}),
            json!({"status":"generated","div":"<div>existing</div>"}),
            json!({"status":"extensions"}),
            json!({"status":"generated","div":null}),
        ] {
            let mut patient = json!({"resourceType":"Patient","id":"p","text":text});
            Links::default().generate_one(&mut patient, &BTreeSet::new());
            assert_eq!(patient["text"], text);
        }
    }

    #[test]
    fn bundle_rules_apply_to_the_whole_subtree_or_to_one_child() {
        let bundle = json!({"resourceType":"Bundle","id":"b","entry":[
            {"resource":{"resourceType":"Patient","id":"p"}},
            {"resource":{"resourceType":"Observation","id":"o"}},
            {"resource":{"resourceType":"Binary","id":"data"}}
        ]});
        for selector in ["*/*", "Bundle/*", "Bundle/b"] {
            let mut v = bundle.clone();
            Links::default().generate_one(&mut v, &BTreeSet::from([selector.into()]));
            assert_eq!(v, bundle);
        }
        for selector in ["Patient/p", "Patient/*"] {
            let mut v = bundle.clone();
            Links::default().generate_one(&mut v, &BTreeSet::from([selector.into()]));
            assert!(v.get("text").is_none());
            assert!(v["entry"][0]["resource"].get("text").is_none());
            assert_eq!(v["entry"][1]["resource"]["text"]["status"], "generated");
            assert!(v["entry"][2]["resource"].get("text").is_none());
        }
    }
}
