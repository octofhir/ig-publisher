//! Generation-off checks for examples and legacy ignoreWarnings.txt locations.
use crate::{
    Issue,
    project::{Declaration, Project, Resource, read_json},
};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{collections::BTreeSet, fs, path::Path};

fn warning(file: &str, code: &str, path: String, message: String) -> Issue {
    Issue {
        file: file.into(),
        severity: "warning",
        code: code.into(),
        path,
        message,
    }
}

fn inspect_example(
    data: &Value,
    path: &str,
    file: &str,
    no_narrative: &BTreeSet<&str>,
    parent_disabled: bool,
    issues: &mut Vec<Issue>,
) {
    let Some(kind) = data["resourceType"].as_str() else {
        return;
    };
    let id = data["id"].as_str().unwrap_or_default();
    if data["resourceType"] == "Observation" && data.pointer("/performer/0").is_none() {
        issues.push(warning(
            file,
            "observation-performer",
            path.into(),
            "An Observation should normally identify the performer.".into(),
        ));
    }
    let disabled = parent_disabled
        || no_narrative.contains("*/*")
        || no_narrative.contains(format!("{kind}/*").as_str())
        || no_narrative.contains(format!("{kind}/{id}").as_str());
    if !matches!(kind, "Bundle" | "Binary" | "Parameters")
        && data.pointer("/text/div").is_none()
        && disabled
    {
        issues.push(warning(
            file,
            "dom-6",
            path.into(),
            "No narrative is present and narrative generation is disabled for this resource."
                .into(),
        ));
    }
    if let Some(entries) = data["entry"].as_array().filter(|_| kind == "Bundle") {
        for (i, entry) in entries.iter().enumerate() {
            let child = &entry["resource"];
            let (Some(ty), Some(id)) = (child["resourceType"].as_str(), child["id"].as_str())
            else {
                continue;
            };
            inspect_example(
                child,
                &format!("{path}.entry[{i}].resource/*{ty}/{id}*/"),
                file,
                no_narrative,
                disabled,
                issues,
            );
        }
    }
    extension_urls(data, path, file, issues);
}

fn extension_urls(data: &Value, path: &str, file: &str, issues: &mut Vec<Issue>) {
    for (i, e) in data["extension"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let path = format!("{path}.extension[{i}]");
        if let Some(url) = e["valueUrl"].as_str().filter(|v| v.starts_with("data:")) {
            issues.push(warning(
                file,
                "inline-url",
                format!("{path}.value.ofType(url)"),
                format!("No definition could be found for URL value '{url}'"),
            ));
        }
        extension_urls(e, &path, file, issues);
    }
}

pub fn check(p: &mut Project, deps: &[Resource], cache: &Path) -> Result<()> {
    check_extension_codes(p, deps);
    let mut systems = deps
        .iter()
        .chain(p.resources.values())
        .filter(|r| r.data["resourceType"] == "CodeSystem")
        .filter_map(|r| r.data["url"].as_str().map(str::to_owned))
        .collect::<BTreeSet<_>>();
    let core = cache.join("hl7.fhir.r4.core#4.0.1/package/.index.json");
    if core.is_file() && !core.is_symlink() {
        let index = read_json(&core)?;
        for row in index["files"].as_array().into_iter().flatten() {
            if row["resourceType"] == "CodeSystem"
                && let Some(url) = row["url"].as_str()
            {
                systems.insert(url.into());
            }
        }
    }
    let definition = &p.guide["definition"];
    let no_narrative = definition["parameter"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v["code"] == "no-narrative")
        .filter_map(|v| v["value"].as_str())
        .collect();
    for (key, r) in &p.resources {
        if matches!(p.declared.get(key), Some(Declaration::Example(_)))
            || r.file.contains("/examples/")
        {
            inspect_example(
                &r.data,
                r.data["resourceType"].as_str().unwrap_or_default(),
                &r.file,
                &no_narrative,
                false,
                &mut p.report.issues,
            );
        }
    }
    for item in definition["resource"].as_array().into_iter().flatten() {
        if let Some(key) = item.pointer("/reference/reference").and_then(Value::as_str)
            && matches!(p.declared.get(key), Some(Declaration::Example(_)))
            && let Some(res) = p.resources.get(key)
            && item.get("description").is_none()
            && res.data.get("description").is_none()
        {
            p.report.issues.push(warning(
                &res.file,
                "missing-description",
                key.into(),
                format!("No description for example {key} in the guide or resource."),
            ));
        }
    }
    if !systems.contains("urn:ietf:bcp:47")
        || deps
            .iter()
            .any(|r| r.data["url"] == "urn:ietf:bcp:47" && r.data["content"] == "not-present")
    {
        p.report.issues.push(warning(
            &p.report.guide,
            "unavailable-language-system",
            "ImplementationGuide.language".into(),
            "The guide language cannot be checked against BCP 47 without its code system.".into(),
        ));
    }
    Ok(())
}

// Use full locations for legacy diagnostics. A rule for one array element
// must never suppress the same warning on its siblings.
fn matches(issue: &Issue, key: &str, line: &str) -> bool {
    if issue.severity == "error" {
        return false;
    }
    if issue.code == "multi-type-binding" {
        let text = line
            .strip_prefix(&format!("INFORMATION: {key}: {}: ", issue.path))
            .unwrap_or(line);
        if let (Some((lhs, a)), Some((rhs, b))) =
            (issue.message.split_once("(["), text.split_once("(["))
            && lhs == rhs
            && let (Some((a, suffix)), Some((b, tail))) = (a.split_once("])"), b.split_once("])"))
        {
            return suffix == tail
                && a.split(", ").collect::<BTreeSet<_>>() == b.split(", ").collect();
        }
    }
    // A bare rule applies to every instance of the same diagnostic.
    if issue.code == "ucum-annotation"
        && line.starts_with("UCUM Codes that contain human readable annotations like {")
        && let Some((_, tail)) = line.split_once('{')
        && let Some((annotation, _)) = tail.split_once('}')
        && issue.message.contains(&format!("{{{annotation}}}"))
    {
        return true;
    }
    if issue.code == "unavailable-code-version"
        && let Some((uri, _)) = issue
            .message
            .strip_prefix("Cannot resolve ")
            .and_then(|s| s.split_once(" at version unspecified."))
        && line
            == format!(
                "A definition for CodeSystem '{uri}' could not be found, so the code cannot be validated"
            )
    {
        return true;
    }
    if issue.code == "unavailable-code-system"
        && let Some(uri) = issue
            .message
            .strip_prefix("No local definition for ")
            .and_then(|s| s.split_once(". Code membership"))
            .map(|(url, _)| url)
    {
        return line
            == format!(
                "A definition for CodeSystem '{uri}' could not be found, so the code cannot be validated"
            )
            || line
                == format!(
                    "WARNING: {key}: {}: A definition for CodeSystem '{uri}' could not be found, so the code cannot be validated",
                    issue.path
                );
    }
    if issue.code == "extension-status"
        && let Some(status) = issue
            .message
            .strip_prefix("Referenced extension ")
            .and_then(|s| s.strip_suffix('.'))
        && let Some((url, state)) = status.split_once(" is ")
        && let Some(rule) = line
            .strip_prefix("The extension ")
            .and_then(|s| s.strip_suffix(&format!(" is {state}")))
        && rule == url
    {
        return true;
    }
    if issue.message == line
        && matches!(
            issue.code.as_str(),
            "missing-questionnaire" | "multi-type-binding"
        )
    {
        return true;
    }
    if issue.code == "markup-in-mapping"
        && line.starts_with("The string value contains text that looks like embedded HTML tags.")
    {
        return true;
    }
    if issue.code == "open-slice" && line == issue.message {
        return true;
    }
    let Some(body) = line.strip_prefix(if issue.severity == "warning" {
        "WARNING: "
    } else {
        "INFORMATION: "
    }) else {
        return false;
    };
    if issue.code == "missing-description" {
        return body.starts_with(&format!("Unable to find ImplementationGuide.definition.resource.description for the resource {key}. "));
    }
    if issue.code == "no-profile-example" {
        return body
            == format!(
                "{}: The Implementation Guide contains no examples for this profile",
                issue.path
            );
    }
    if issue.code == "indirect-example" {
        return body
            == format!(
                "{}: The Implementation Guide contains no explicitly linked examples for this profile",
                issue.path
            );
    }
    let Some(text) = body.strip_prefix(&format!("{key}: {}: ", issue.path)) else {
        return false;
    };
    match issue.code.as_str() {
        "pattern-discriminator" => {
            text.starts_with("The discriminator type 'pattern' is deprecated in R5+")
        }
        "open-slice" => text == issue.message,
        "repeating-pattern" => text.starts_with("The repeating element has a pattern."),
        "dom-6" => text.starts_with("Constraint failed: dom-6: "),
        "unavailable-code-system" => text
            .strip_prefix("A definition for CodeSystem '")
            .and_then(|s| s.split_once("' could not be found"))
            .is_some_and(|(system, _)| {
                issue
                    .message
                    .starts_with(&format!("No local definition for {system}. "))
            }),
        "hl7-terminology-url" => {
            text.starts_with("Most code systems defined in HL7 IGs will need to move to THO ")
        }
        _ => text == issue.message,
    }
}

pub fn suppress(p: &mut Project, root: &Path) -> Result<Vec<Issue>> {
    let path = root.join("input/ignoreWarnings.txt");
    if !path.is_file() {
        return Ok(vec![]);
    }
    ensure!(
        path.canonicalize()?.starts_with(root),
        "ignoreWarnings.txt escapes project"
    );
    let text = fs::read_to_string(path)?;
    let rules: Vec<_> = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
        .collect();
    let mut suppressed = vec![];
    let guide = format!(
        "ImplementationGuide/{}",
        p.guide["id"].as_str().unwrap_or_default()
    );
    for issue in std::mem::take(&mut p.report.issues) {
        let key = p
            .resources
            .iter()
            .find(|(_, res)| res.file == issue.file)
            .map_or(guide.as_str(), |(k, _)| k.as_str());
        if rules.iter().any(|line| matches(&issue, key, line)) {
            suppressed.push(issue);
        } else {
            p.report.issues.push(issue);
        }
    }
    Ok(suppressed)
}

// Only recommend stable patch/minor updates already present in this R4 cache.
// A different installed version never substitutes for the requested dependency.
pub(crate) fn release(s: &str) -> Option<[u32; 3]> {
    let mut parts = s.split('.');
    let v = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(v)
}

pub fn dependency_age(p: &mut Project, cache: &Path, today: chrono::NaiveDate) {
    let Some(limit) = today.checked_sub_months(chrono::Months::new(3)) else {
        return;
    };
    if p.report.dependencies.is_empty() {
        return;
    }
    let Ok(dirs) = fs::read_dir(cache) else {
        return;
    };
    let ids: Vec<_> = dirs
        .flatten()
        .filter_map(|d| d.file_name().into_string().ok())
        .collect();
    for (i, id) in p.report.dependencies.iter().enumerate() {
        let Some((name, version)) = id.split_once('#') else {
            continue;
        };
        let Some(current) = release(version) else {
            continue;
        };
        let manifest = |id: &str| -> Option<Value> {
            let path = cache.join(id).join("package/package.json");
            if path.is_symlink() {
                return None;
            }
            let m = read_json(&path).ok()?;
            (m["name"] == name && m["version"] == id.split_once('#')?.1).then_some(m)
        };
        let Some(installed) = manifest(id) else {
            continue;
        };
        let Some(date) = installed["date"]
            .as_str()
            .and_then(|s| s.get(..8))
            .and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y%m%d").ok())
        else {
            continue;
        };
        if date >= limit {
            continue;
        }
        let newer = ids
            .iter()
            .filter_map(|candidate| {
                let (other, v) = candidate.split_once('#')?;
                if other != name {
                    return None;
                }
                let next = release(v)?;
                if (next[0] != current[0] && !name.starts_with("hl7.terminology."))
                    || next <= current
                {
                    return None;
                }
                manifest(candidate)?["fhirVersions"]
                    .as_array()?
                    .contains(&Value::from("4.0.1"))
                    .then_some((next, v))
            })
            .max();
        if let Some((_, v)) = newer {
            p.report.issues.push(warning(
                &p.report.guide,
                "older-dependency",
                format!("ImplementationGuide.dependsOn[{i}]"),
                format!(
                    "{id} was released on {date}. A newer R4 version ({v}) is available locally."
                ),
            ));
        }
    }
}

pub fn menu(p: &mut Project, root: &Path) -> Result<()> {
    use quick_xml::{Reader, events::Event};
    let file = "fsh-generated/includes/menu.xml";
    let path = root.join(file);
    if !path.is_file() {
        return Ok(());
    }
    ensure!(
        path.canonicalize()?.starts_with(root),
        "menu escapes project"
    );
    let mut reader = Reader::from_file(path)?;
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e) | Event::Empty(e)) if e.local_name().as_ref() == "a" => {
                let attr = |key: &str, value: &str| {
                    e.attributes()
                        .flatten()
                        .any(|a| a.key.as_ref() == key && a.value.as_ref() == value)
                };
                if attr("href", "#") && attr("data-toggle", "dropdown") {
                    p.report.error(
                        file,
                        "menu-dropdown",
                        "Dropdown links must use a page such as menu.html instead of '#'.",
                    );
                    return Ok(());
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}

// A code can occur in an expansion even when the referenced release of its
// CodeSystem is unavailable. Report inability to check that release separately
// from the schema validator's membership check.
fn check_extension_codes(project: &mut Project, deps: &[Resource]) {
    use std::collections::BTreeMap;
    let mut bindings = BTreeMap::new();
    let mut expansions = BTreeMap::new();
    let mut releases = BTreeSet::new();
    for r in deps.iter().chain(project.resources.values()) {
        let data = &r.data;
        let Some(url) = data["url"].as_str() else {
            continue;
        };
        match data["resourceType"].as_str() {
            Some("StructureDefinition") if data["type"] == "Extension" => {
                for e in data
                    .pointer("/differential/element")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if e["path"] == "Extension.value[x]"
                        && e["binding"]["strength"] == "required"
                        && let Some(v) = e["binding"]["valueSet"].as_str()
                    {
                        bindings.insert(url, v);
                    }
                }
            }
            Some("ValueSet")
                if let Some(rows) = data
                    .pointer("/expansion/contains")
                    .and_then(Value::as_array) =>
            {
                expansions.insert(url, (data["version"].as_str(), rows));
            }
            Some("CodeSystem")
                if data["content"] == "complete"
                    && let Some(version) = data["version"].as_str() =>
            {
                releases.insert((url, version));
            }
            _ => {}
        }
    }
    for r in project.resources.values() {
        for (i, e) in r.data["extension"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let (Some(url), Some(code)) = (e["url"].as_str(), e["valueCode"].as_str()) else {
                continue;
            };
            let Some(&binding) = bindings.get(url) else {
                continue;
            };
            let (vs, version) = binding
                .split_once('|')
                .map_or((binding, None), |(u, v)| (u, Some(v)));
            let Some(&(actual, rows)) = expansions.get(vs) else {
                continue;
            };
            if version.is_some() && version != actual {
                continue;
            }
            let mut found = rows.iter().filter(|row| row["code"] == code);
            if let Some(row) = found.next()
                && found.next().is_none()
                && let (Some(system), Some(release)) =
                    (row["system"].as_str(), row["version"].as_str())
                && !releases.contains(&(system, release))
            {
                project.report.issues.push(Issue {
                    file: r.file.clone(),
                    severity: "warning",
                    code: "unavailable-code-version".into(),
                    path: format!(
                        "{}.extension[{i}].value.ofType(code).system",
                        r.data["resourceType"].as_str().unwrap_or_default()
                    ),
                    message: format!("No local release of {system} at {release}."),
                });
                project.report.issues.push(Issue{file:r.file.clone(),severity:"error",code:"unverified-required-code".into(),
                    path:format!("{}.extension[{i}].value.ofType(code)",r.data["resourceType"].as_str().unwrap_or_default()),
                    message:format!("Code {code} occurs in {binding}, but its required CodeSystem {system}|{release} cannot be verified offline.")});
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_terminology_suppression_does_not_hide_an_explicit_version() {
        let line = "A definition for CodeSystem 'urn:example' could not be found, so the code cannot be validated";
        let mut issue = warning(
            "example.json",
            "unavailable-code-version",
            "Observation.code".into(),
            "Cannot resolve urn:example at version unspecified. Available versions {}.".into(),
        );
        assert!(matches(&issue, "Observation/o", line));
        assert!(!matches(
            &issue,
            "Observation/o",
            &line.replace("urn:example", "urn:another")
        ));
        issue.message = issue.message.replace("unspecified", "2.0");
        assert!(!matches(&issue, "Observation/o", line));
    }

    #[test]
    fn suppress_only_matching_types_and_location_and_never_errors() {
        let mut issue = Issue {
            file: "example.json".into(),
            severity: "information",
            code: "multi-type-binding".into(),
            path: "StructureDefinition.differential.element[3].binding".into(),
            message: "Binding ([Coding, string]) on choice".into(),
        };
        let key = "StructureDefinition/example";
        let line = format!(
            "INFORMATION: {key}: {}: Binding ([string, Coding]) on choice",
            issue.path
        );
        assert!(matches(&issue, key, &line));
        assert!(!matches(&issue, key, &line.replace("[3]", "[4]")));
        assert!(!matches(&issue, key, &line.replace("string", "Quantity")));
        assert!(!matches(&issue, "StructureDefinition/another", &line));
        issue.severity = "error";
        assert!(!matches(&issue, key, &line));
        assert!(!matches(&issue, key, &issue.message));
    }
}
