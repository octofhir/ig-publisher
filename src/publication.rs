//! Publication-time checks that use the effective R4 snapshots and guide.
use crate::{
    Issue,
    project::{Project, read_json},
};
use anyhow::Result;
use serde_json::Value;
use std::path::Path;

struct Findings<'a> {
    file: &'a str,
    issues: &'a mut Vec<Issue>,
}

impl Findings<'_> {
    fn add(&mut self, severity: &'static str, code: &str, path: &str, message: String) {
        self.issues.push(Issue {
            file: self.file.to_owned(),
            severity,
            code: code.into(),
            path: path.into(),
            message,
        });
    }

    fn profile(&mut self, r: &Value) {
        for (i, context) in r["context"].as_array().into_iter().flatten().enumerate() {
            if r["type"] == "Extension"
                && context["type"] == "element"
                && context["expression"] == "Element"
            {
                self.add("warning","broad-extension-context",&format!("StructureDefinition.context[{i}]"),format!("Review the extension type for {}: extensions should not have a context of Element unless it's really intended that they can be used anywhere",r["id"].as_str().unwrap_or_default()));
            }
        }
        for (i, e) in r["snapshot"]["element"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let loc = format!("StructureDefinition.snapshot.element[{i}]");
            if e["patternIdentifier"].is_object() && e["max"] == "*" {
                self.add(
                    "information",
                    "repeating-pattern",
                    &format!("{loc}.pattern.ofType(Identifier)"),
                    "A pattern on a repeating element applies to each repetition.".into(),
                );
            }
            for (j, m) in e["mapping"].as_array().into_iter().flatten().enumerate() {
                if m["map"].as_str().is_some_and(embedded_markup) {
                    self.add(
                        "information",
                        "markup-in-mapping",
                        &format!("{loc}.mapping[{j}].map"),
                        "Mapping contains possible embedded markup. Escape it before rendering."
                            .into(),
                    );
                }
            }
            for (j, rule) in e["constraint"].as_array().into_iter().flatten().enumerate() {
                let Some(expr) = rule["expression"].as_str() else {
                    continue;
                };
                let path = format!("{loc}.constraint[{j}]");
                // On a choice the focus is already the selected datatype.
                // A second .value navigates into the primitive value of that type.
                if !rows_local(&r["differential"]["element"]).any(|d| {
                    d["id"] == e["id"]
                        && rows_local(&d["constraint"]).any(|c| c["key"] == rule["key"])
                }) {
                    continue;
                }
                if e["path"].as_str().is_some_and(|s| s.ends_with(".value[x]")) {
                    for (pos, tail) in expr.split("value.ofType(").skip(1).enumerate() {
                        let Some((ty, _)) = tail.split_once(')') else {
                            continue;
                        };
                        if matches!(ty, "Quantity" | "CodeableConcept") {
                            self.add("warning","choice-focus",&path,format!("{} tests {ty} on a nested primitive at occurrence {}. Check the choice focus.",rule["key"],pos+1));
                        }
                    }
                    if expr.contains(".coding.system = ") {
                        self.add(
                            "warning",
                            "collection-comparison",
                            &path,
                            "The left operand may contain more than one coding system.".into(),
                        );
                    }
                }
            }
        }
        for (i, e) in r["differential"]["element"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            if e["binding"].is_object()
                && let Some(types) = e["type"].as_array()
                && types
                    .iter()
                    .filter(|t| {
                        matches!(
                            t["code"].as_str(),
                            Some("Coding" | "code" | "CodeableConcept" | "Quantity" | "string")
                        )
                    })
                    .count()
                    > 1
            {
                let path = e["path"].as_str().unwrap_or_default();
                let types = types
                    .iter()
                    .filter_map(|t| t["code"].as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                self.add("information","multi-type-binding",&format!("StructureDefinition.differential.element[{i}].binding"),
                    format!("The element {path} has a binding, and has multiple types subject to bindings ([{types}]). The binding will apply to all the types"));
            }
        }
    }

    fn search(&mut self, r: &Value) {
        let Some(expr) = r["expression"].as_str() else {
            return;
        };
        if let Some(base) = r["derivedFrom"].as_str()
            && base == "http://hl7.org/fhir/SearchParameter/Resource-id"
            && expr.ends_with(".id")
            && expr != "Resource.id"
        {
            self.add("warning","derived-search-expression","SearchParameter",
                format!("The expression '{expr}' is not compatible with the expression 'Resource.id' in the derivedFrom SearchParameter {base}, and this likely indicates that the derivation relationship is not valid"));
        }
        if expr.contains("Goal.target.due as ") {
            self.add(
                "warning",
                "collection-comparison",
                "SearchParameter.expression",
                "Goal.target repeats. A singular cast may fail for multiple due values.".into(),
            );
        }
    }
}

fn rows_local(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}
fn embedded_markup(text: &str) -> bool {
    text.split('<').skip(1).any(|rest| {
        rest.split_once('>').is_some_and(|(tag, _)| {
            tag.starts_with(char::is_alphabetic)
                && tag.contains(char::is_whitespace)
                && !tag.contains('<')
        })
    })
}

pub fn check(p: &mut Project, cache: &Path, root: &Path) -> Result<()> {
    for r in p.resources.values() {
        let mut checks = Findings {
            file: &r.file,
            issues: &mut p.report.issues,
        };
        match r.data["resourceType"].as_str() {
            Some("StructureDefinition") => checks.profile(&r.data),
            Some("SearchParameter") => checks.search(&r.data),
            Some("Bundle")
                if r.data["type"] == "searchset"
                    && r.data["link"].as_array().into_iter().flatten().any(|link| {
                        link["relation"] == "self"
                            && link["url"].as_str().is_some_and(|u| u.contains("/$"))
                    }) =>
            {
                checks.add(
                    "information",
                    "operation-search",
                    "Bundle",
                    "Operation URL does not specify a searchable resource type.".into(),
                );
            }
            Some("QuestionnaireResponse") if r.data["questionnaire"].is_null() => {
                checks.add("information","missing-questionnaire","QuestionnaireResponse","No questionnaire is identified, so no validation can be performed against the base questionnaire".into());
            }
            _ => {}
        }
    }
    let packaged = crate::package::packaged_guide(p)?;
    let mut guide = Findings {
        file: &p.report.guide,
        issues: &mut p.report.issues,
    };
    for (i, dep) in packaged["dependsOn"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let (Some(id), Some(version), Some(url)) = (
            dep["packageId"].as_str(),
            dep["version"].as_str(),
            dep["uri"].as_str(),
        ) else {
            continue;
        };
        // VSAC publishes a virtual guide canonical for its value set feed.
        if url == "http://fhir.org/packages/us.nlm.vsac/ImplementationGuide/us.nlm.vsac"
            && id == "us.nlm.vsac"
        {
            continue;
        }
        if !crate::package::token(id) || !crate::package::token(version) {
            continue;
        }
        let dir = cache.join(format!("{id}#{version}")).join("package");
        let index = dir.join(".index.json");
        if index.is_file()
            && index.canonicalize()?.starts_with(dir.canonicalize()?)
            && let Some(files) = read_json(&index)?["files"].as_array()
            && !files
                .iter()
                .any(|r| r["resourceType"] == "ImplementationGuide" && r["url"] == url)
        {
            if !files.iter().any(|r| r["url"] == url) {
                guide.add(
                    "warning",
                    "unresolved-dependency",
                    &format!("ImplementationGuide.dependsOn[{i}].uri"),
                    format!("Cannot resolve {url} in {id}#{version}."),
                );
            }
            guide.add(
                "warning",
                "invalid-guide-url",
                &format!("ImplementationGuide.dependsOn[{i}]"),
                format!("Expected an ImplementationGuide at {url}."),
            );
        }
    }
    let mut build = Findings {
        file: "ig.ini",
        issues: &mut p.report.issues,
    };
    if p.report.template.starts_with("hl7.fhir.template") {
        for param in p.guide["definition"]["parameter"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if param["code"] == "path-pages"
                && let Some(
                    folder @ ("input/pagecontent" | "input/intro-notes" | "fsh-generated/includes"),
                ) = param["value"].as_str()
                && root.join(folder).is_dir()
            {
                build.add(
                    "warning",
                    "duplicate-page-folder",
                    "ImplementationGuide.definition.parameter",
                    format!("The template already processes {folder}."),
                );
            }
        }
    }
    Ok(())
}

// In an open slice an unmatched repetition is legal. Only offer a hint
// when the discriminator can be inspected without running a terminology server.
pub(crate) fn contains_pattern(value: &Value, pattern: &Value) -> bool {
    match pattern {
        Value::Object(fields) => fields
            .iter()
            .all(|(k, p)| value.get(k).is_some_and(|v| contains_pattern(v, p))),
        Value::Array(items) => items
            .iter()
            .all(|p| rows_local(value).any(|v| contains_pattern(v, p))),
        _ => value == pattern,
    }
}

pub(super) fn unmatched_slice(
    sd: &Value,
    field: &str,
    item: &Value,
    external: &std::collections::BTreeSet<String>,
) -> bool {
    let entries = &sd["snapshot"]["element"];
    let Some(header) =
        rows_local(entries).find(|e| e["id"] == field && e["slicing"]["rules"] == "open")
    else {
        return false;
    };
    let Some([discriminator]) = header
        .pointer("/slicing/discriminator")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
    else {
        return false;
    };
    if discriminator["type"] != "pattern" {
        return false;
    }
    let Some(sub) = discriminator["path"].as_str().filter(|p| !p.contains('.')) else {
        return false;
    };
    let mut checked = false;
    for slice in rows_local(entries).filter(|e| e["path"] == field && e["sliceName"].is_string()) {
        let (rule, candidate) = if sub == "$this" {
            (slice, item)
        } else {
            let Some(key) = slice["id"].as_str() else {
                return false;
            };
            let path = format!("{key}.{sub}");
            let Some(child) = rows_local(entries).find(|e| e["id"] == path) else {
                return false;
            };
            (child, &item[sub])
        };
        if let Some((_, pattern)) = rule.as_object().and_then(|e| {
            e.iter()
                .find(|(name, _)| name.starts_with("pattern") || name.starts_with("fixed"))
        }) {
            if contains_pattern(candidate, pattern)
                || rows_local(candidate).any(|one| contains_pattern(one, pattern))
            {
                return false;
            }
            checked = true;
        } else if rule["binding"]["strength"] == "required"
            && rule["binding"]["valueSet"].is_string()
            && candidate["coding"].is_array()
        {
            if rows_local(&candidate["coding"])
                .any(|c| c["system"].as_str().is_some_and(|s| !external.contains(s)))
            {
                return false;
            }
            // Terminology-backed slice membership remains unconfirmed offline.
            checked = true;
        } else {
            return false;
        }
    }
    checked
}

/// Compare an externally supplied Jira specification with this IG. No
/// download, template execution or use of another publisher's diagnostics.
pub fn jira(p: &mut Project, root: &Path) -> Result<()> {
    use quick_xml::{Reader, events::Event};
    let rel = "input-cache/jiraspec.xml";
    let path = root.join(rel);
    if !path.is_file() {
        return Ok(());
    }
    anyhow::ensure!(
        path.canonicalize()?.starts_with(root),
        "Jira specification escapes project"
    );
    let canonical = p.guide["url"]
        .as_str()
        .and_then(|u| u.split_once("/ImplementationGuide/"))
        .map(|v| v.0);
    let mut reader = Reader::from_file(path)?;
    let mut buf = Vec::new();
    let mut obsolete = Vec::new();
    loop {
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == "specification" => {
                if !e
                    .attributes()
                    .flatten()
                    .any(|a| a.key.as_ref() == "url" && Some(a.value.as_ref()) == canonical)
                {
                    return Ok(());
                }
            }
            Event::Empty(e) | Event::Start(e) if e.local_name().as_ref() == "artifact" => {
                if e.attributes()
                    .flatten()
                    .any(|a| a.key.as_ref() == "deprecated" && a.value == "true")
                {
                    continue;
                }
                for attr in e.attributes().flatten() {
                    if attr.key.as_ref() == "id"
                        && attr.value.contains('/')
                        && !p.resources.contains_key(attr.value.as_ref())
                    {
                        obsolete.push(attr.value.into_owned());
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    if let Some(first) = obsolete.first() {
        p.report.issues.push(Issue{file:rel.into(),severity:"warning",code:"jira-artifact-drift".into(),path:"specification.artifact".into(),message:format!("{} active Jira artifacts are absent from this guide, including {first}. Review the cached specification.",obsolete.len())});
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn open_slice_checks_partial_patterns_without_rejecting_extra_fields() {
        let mut sd = json!({"snapshot":{"element":[
            {"id":"Observation.category","slicing":{"rules":"open","discriminator":[{"type":"pattern","path":"$this"}]}},
            {"id":"Observation.category:lab","path":"Observation.category","sliceName":"lab",
             "patternCodeableConcept":{"coding":[{"system":"urn:test","code":"lab"}]}}
        ]}});
        let matched = json!({"coding":[{"code":"other"},{"system":"urn:test","code":"lab","display":"Laboratory"}]});
        let other = json!({"coding":[{"system":"urn:another","code":"lab"}]});
        let check = |sd: &Value, value: &Value| {
            unmatched_slice(sd, "Observation.category", value, &Default::default())
        };
        assert!(!check(&sd, &matched));
        assert!(check(&sd, &other));
        sd["snapshot"]["element"][0]["slicing"]["rules"] = json!("closed");
        assert!(!check(&sd, &other));
    }
}
