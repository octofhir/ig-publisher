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

pub fn metadata(project: &mut Project, deps: &[Resource]) {
    let guide = &project.guide;
    let hl7 = hl7(guide);
    let known = deps
        .iter()
        .chain(project.resources.values())
        .filter(|r| r.data["resourceType"] == "CodeSystem")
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
        if data["resourceType"] == "ImplementationGuide"
            && hl7
            && !data["extension"].as_array().into_iter().flatten().any(|e| {
                e["url"] == "http://hl7.org/fhir/StructureDefinition/structuredefinition-fmm"
            })
        {
            issue(
                "warning",
                "missing-fmm",
                "ImplementationGuide.extension".into(),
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
            for (i, include) in data
                .pointer("/compose/include")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .enumerate()
            {
                if include.get("concept").is_some() {
                    issue(
                        "information",
                        "offline-concepts",
                        format!("ValueSet.compose.include[{i}]"),
                        "Included concepts have not been checked by a terminology server.".into(),
                    );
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
            if !has_oid {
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
