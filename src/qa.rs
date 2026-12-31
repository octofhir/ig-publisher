use crate::{
    Issue,
    project::{Declaration, Project, Resource},
};
use octofhir_fhirschema::{FhirVersion, get_schemas};
use serde_json::Value;
use std::collections::BTreeSet;

fn choice_group(path: &str) -> Option<&'static str> {
    let mut parts = path.split('.');
    let schema = get_schemas(FhirVersion::R4).get(parts.next()?)?;
    let mut fields = schema.elements.as_ref()?;
    let mut parts = parts.peekable();
    while let Some(part) = parts.next() {
        let field = fields.get(part.split('[').next()?)?;
        if parts.peek().is_none() {
            return field.choice_of.as_deref();
        }
        fields = field.elements.as_ref()?;
    }
    None
}

// Group cascading validator diagnostics on the same instance. Retain both
// messages and the most specific location, including the array index.
pub fn group_errors(issues: &mut Vec<Issue>) {
    let mut i = 0;
    while i < issues.len() {
        let parent = &issues[i];
        let choice = parent
            .message
            .strip_prefix("Required element '")
            .and_then(|s| s.strip_suffix("' is missing"));
        let embedded = parent.code == "FS1014"
            && parent.message
                == "Embedded resource does not match the permitted types or structural profiles";
        if parent.severity == "error" && (embedded || (parent.code == "FS1011" && choice.is_some()))
        {
            let prefix = format!("{}.", parent.path);
            let child = issues.iter().position(|c| {
                c.severity == "error"
                    && c.file == parent.file
                    && c.path.starts_with(&prefix)
                    && ((embedded && c.code == "FS1014" && c.message.starts_with("Unknown code '"))
                        || (!embedded
                            && c.code == "FS1001"
                            && c.path
                                .rsplit_once('.')
                                .is_some_and(|(p, _)| p == parent.path)
                            && choice_group(&c.path) == choice))
            });
            if let Some(j) = child {
                let message = if embedded {
                    format!("{} ({})", issues[j].message, parent.message)
                } else {
                    format!(
                        "Invalid choice type at {}. {}. {}",
                        issues[j].path, parent.message, issues[j].message
                    )
                };
                issues[j].message = message;
                issues.remove(i);
                continue;
            }
        }
        i += 1;
    }
}

// A Bundle example can exercise a profile via a typed entry slice even
// when the contained entry has no explicit meta.profile.
pub fn bundle_profiles<'a>(
    project: &'a Project,
    example: &Value,
    profiles: &BTreeSet<&str>,
) -> BTreeSet<&'a str> {
    let mut found = BTreeSet::new();
    if example["resourceType"] != "Bundle" {
        return found;
    }
    for r in project.resources.values() {
        let sd = &r.data;
        if sd["resourceType"] != "StructureDefinition"
            || sd["type"] != "Bundle"
            || !sd["url"].as_str().is_some_and(|url| profiles.contains(url))
        {
            continue;
        }
        for row in sd
            .pointer("/differential/element")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if row["path"] != "Bundle.entry.resource" {
                continue;
            }
            for ty in row["type"].as_array().into_iter().flatten() {
                if example["entry"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|entry| entry["resource"]["resourceType"] == ty["code"])
                {
                    found.extend(
                        ty["profile"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str),
                    );
                }
            }
        }
    }
    found
}

pub fn hl7(ig: &Value) -> bool {
    ig["url"]
        .as_str()
        .and_then(|s| url::Url::parse(s).ok())
        .is_some_and(|u| matches!(u.host_str(), Some("hl7.org" | "fhir.org")))
}

pub const WG: &str = "http://hl7.org/fhir/StructureDefinition/structuredefinition-wg";
pub const STATUS: &str =
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status";

fn concept_count(value: &Value) -> u64 {
    value["concept"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|child| 1 + concept_count(child))
        .sum()
}

fn typed_extension_access(expression: &str) -> bool {
    use octofhir_fhirpath::{ast::ExpressionNode as Node, parser::parse_ast};
    fn extension(node: &Node) -> bool {
        match node {
            Node::Identifier(id) => id.name == "extension",
            Node::PropertyAccess(p) => p.property == "extension",
            Node::MethodCall(m) if m.method == "where" => extension(&m.object),
            Node::MethodCall(m) => m.method == "extension",
            Node::Filter(f) => extension(&f.base),
            _ => false,
        }
    }
    matches!(parse_ast(expression),Ok(Node::PropertyAccess(p)) if
        p.property.strip_prefix("value").is_some_and(|suffix| suffix.starts_with(char::is_uppercase)) && extension(&p.object))
}

fn coded_filter(system: &str, filter: &Value) -> bool {
    let property = filter["property"].as_str().unwrap_or_default();
    match filter["op"].as_str() {
        Some("is-a" | "descendent-of" | "is-not-a" | "generalizes") => property == "concept",
        Some("=") if system == "http://loinc.org" => matches!(
            property,
            "CLASS"
                | "SCALE_TYP"
                | "COMPONENT"
                | "PROPERTY"
                | "TIME_ASPCT"
                | "SYSTEM"
                | "METHOD_TYP"
        ),
        _ => false,
    }
}

pub fn metadata(project: &mut Project, deps: &[Resource]) {
    let guide = &project.guide;
    let hl7 = hl7(guide);
    let auto_oid =
        crate::site::parameters(guide).any(|(k, v)| k == "auto-oid-root" && !v.is_empty());
    let mut oids = std::collections::BTreeMap::<&str, BTreeSet<&str>>::new();
    for r in project
        .resources
        .values()
        .filter(|r| r.data["url"].is_string())
    {
        for id in r.data["identifier"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["use"] != "old")
        {
            if let Some(oid) = id["value"].as_str().filter(|s| s.starts_with("urn:oid:")) {
                oids.entry(oid).or_default().insert(&r.file);
            }
        }
    }
    for (oid, owners) in oids.into_iter().filter(|(_, o)| o.len() > 1) {
        for file in &owners {
            project.report.issues.push(Issue {
                file: (*file).into(),
                severity: "error",
                code: "duplicate-oid".into(),
                path: "Resource".into(),
                message: format!("OID {oid} is assigned to more than one resource: {owners:?}"),
            });
        }
    }
    let known = deps
        .iter()
        .chain(project.resources.values())
        .filter(|r| r.data["resourceType"] == "CodeSystem" && r.data["content"] != "not-present")
        .filter_map(|r| r.data["url"].as_str())
        .collect::<BTreeSet<_>>();
    let complete = deps
        .iter()
        .chain(project.resources.values())
        .filter(|r| r.data["resourceType"] == "CodeSystem" && r.data["content"] == "complete")
        .filter_map(|r| r.data["url"].as_str())
        .collect::<BTreeSet<_>>();
    let definitions = project
        .resources
        .iter()
        .filter(|(key, r)| {
            !matches!(project.declared.get(*key), Some(Declaration::Example(_)))
                && !r.file.contains("/examples/")
        })
        .map(|(_, r)| (&r.file, &r.data));
    for (file, data) in definitions.chain(std::iter::once((&project.report.guide, guide))) {
        let mut issue = |severity, code: &str, path: String, message: String| {
            project.report.issues.push(Issue {
                file: file.clone(),
                severity,
                code: code.into(),
                path,
                message,
            });
        };
        let kind = data["resourceType"].as_str().unwrap_or_default();
        if hl7
            && guide["packageId"]
                .as_str()
                .is_some_and(|id| id.starts_with("hl7."))
            && data["url"].is_string()
        {
            let has = |url: &str| {
                data["extension"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|e| e["url"] == url)
            };
            if !has(WG) {
                issue(
                    "error",
                    "missing-wg",
                    kind.into(),
                    "An HL7 canonical resource must identify its owning committee.".into(),
                );
            }
            if kind == "ImplementationGuide" {
                if !has(WG) {
                    issue(
                        "error",
                        "missing-guide-wg",
                        kind.into(),
                        "The HL7 guide must explicitly declare the workgroup extension.".into(),
                    );
                }
                if !has(STATUS) {
                    issue(
                        "error",
                        "missing-guide-status",
                        kind.into(),
                        "The HL7 guide must explicitly declare its standards status.".into(),
                    );
                }
            }
        }
        if kind == "CodeSystem"
            && data["content"] == "complete"
            && let Some(count) = data["count"].as_u64()
        {
            let actual = concept_count(data);
            if actual != count {
                issue(
                    "error",
                    "concept-count",
                    "CodeSystem.count".into(),
                    format!(
                        "Expected {count} concepts in this complete CodeSystem, found {actual}."
                    ),
                );
            }
        }
        if kind == "SearchParameter"
            && let Some(expr) = data["expression"].as_str()
            && typed_extension_access(expr)
        {
            issue(
                "error",
                "search-choice-path",
                "SearchParameter.expression".into(),
                "FHIRPath expressions must use Extension.value and ofType() for typed choices."
                    .into(),
            );
        }
        if data["resourceType"] == "ImplementationGuide"
            && hl7
            && !data["extension"].as_array().into_iter().flatten().any(|e| {
                e["url"] == "http://hl7.org/fhir/StructureDefinition/structuredefinition-fmm"
            })
        {
            issue(
                "warning",
                "missing-fmm",
                "ImplementationGuide".into(),
                "HL7 guides should declare a FHIR maturity level.".into(),
            );
        }
        if data["resourceType"] == "CodeSystem"
            && hl7
            && !data["url"]
                .as_str()
                .is_some_and(|s| s.starts_with("http://terminology.hl7.org/"))
        {
            issue(
                "information",
                "hl7-terminology-url",
                "CodeSystem".into(),
                "Consider whether this CodeSystem belongs in HL7 Terminology.".into(),
            );
        }
        if data["resourceType"] == "ValueSet" {
            for group in ["include", "exclude"] {
                for (i, include) in data["compose"]
                    .get(group)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    if let Some(system) = include["system"].as_str()
                        && !complete.contains(system)
                    {
                        for (j, filter) in include["filter"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .enumerate()
                        {
                            if coded_filter(system, filter) {
                                issue(
                                    "error",
                                    "unverified-filter-code",
                                    format!("ValueSet.compose.{group}[{i}].filter[{j}]"),
                                    format!(
                                        "Cannot verify filter code {} without a complete local CodeSystem or terminology service for {system}.",
                                        filter["value"]
                                    ),
                                );
                            }
                        }
                    }
                }
            }
        }
        for (i, concept) in data["jurisdiction"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            for (j, coding) in concept["coding"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                if let Some(system) = coding["system"].as_str()
                    && !known.contains(system)
                {
                    issue(
                        "warning",
                        "unavailable-jurisdiction-system",
                        format!(
                            "{}.jurisdiction[{i}].coding[{j}].system",
                            data["resourceType"].as_str().unwrap_or_default()
                        ),
                        format!(
                            "No local definition for {system}. Jurisdiction code could not be checked."
                        ),
                    );
                }
            }
        }
        if matches!(
            data["resourceType"].as_str(),
            Some(
                "CodeSystem"
                    | "ValueSet"
                    | "StructureDefinition"
                    | "CapabilityStatement"
                    | "SearchParameter"
                    | "OperationDefinition"
                    | "ImplementationGuide"
            )
        ) {
            let has_oid = data["identifier"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|v| {
                    v["use"] != "old"
                        && v["value"]
                            .as_str()
                            .is_some_and(|s| s.starts_with("urn:oid:"))
                });
            if !has_oid && !auto_oid {
                let severity = if matches!(
                    data["resourceType"].as_str(),
                    Some("CodeSystem" | "ValueSet")
                ) {
                    if hl7 { "error" } else { "warning" }
                } else {
                    "information"
                };
                let message = if severity == "error" {
                    "HL7 terminology resources require an OID."
                } else {
                    "Consider an OID for interoperability with OID-based systems."
                };
                issue(severity, "missing-oid", "identifier".into(), message.into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn issue(code: &str, path: &str, message: &str) -> Issue {
        Issue {
            file: "task.json".into(),
            severity: "error",
            code: code.into(),
            path: path.into(),
            message: message.into(),
        }
    }
    #[test]
    fn choice_errors_stay_separate_across_items_and_unknown_fields() {
        let mut issues = vec![
            issue(
                "FS1011",
                "Task.input[0]",
                "Required element 'value' is missing",
            ),
            issue(
                "FS1001",
                "Task.input[1].valueString",
                "Unknown element 'valueString'",
            ),
            issue(
                "FS1001",
                "Task.input[0].valueOops",
                "Unknown element 'valueOops'",
            ),
        ];
        group_errors(&mut issues);
        assert_eq!(issues.len(), 3);
        issues.push(issue(
            "FS1001",
            "Task.input[0].valueString",
            "Unknown element 'valueString'",
        ));
        group_errors(&mut issues);
        assert_eq!(issues.len(), 3);
        assert!(
            issues.iter().any(|i| i.path == "Task.input[0].valueString"
                && i.message.contains("Invalid choice type"))
        );
    }
}

#[cfg(test)]
mod publication_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn choice_path_checks_use_the_parsed_expression() {
        assert!(typed_extension_access(
            "Condition.extension.where(url = 'urn:test').valueDateTime"
        ));
        assert!(!typed_extension_access(
            "Condition.extension.where(url = 'urn:test').value.ofType(dateTime)"
        ));
        assert!(!typed_extension_access(
            "'Condition.extension.where(true).valueDateTime'"
        ));
    }

    #[test]
    fn count_nested_concepts_and_distinguish_filter_values() {
        assert_eq!(
            concept_count(&json!({"concept":[{"concept":[{},{}]},{}]})),
            4
        );
        assert!(coded_filter(
            "urn:test",
            &json!({"property":"concept","op":"is-a"})
        ));
        assert!(!coded_filter(
            "urn:test",
            &json!({"property":"concept","op":"exists"})
        ));
    }
}
