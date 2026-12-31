//! R4 type cells and profile targets. Keep versioned canonicals in the data.
use super::*;

const R4: &str = "http://hl7.org/fhir/R4";
const SD: &str = "http://hl7.org/fhir/StructureDefinition/";

fn anchor(path: &str, title: &str) -> String {
    format!("<a href=\"{}\">{}</a>", esc(path), esc(title))
}

fn core(code: &str, resource: bool) -> String {
    let page = match code {
        "Reference" | "canonical" => "references.html".into(),
        "xhtml" => "narrative.html#xhtml".into(),
        "Extension" => "extensibility.html#Extension".into(),
        "Resource" | "Element" if !resource => return esc(code),
        "observation-vitalsigns" => "vitalsigns.html".into(),
        "RelatedArtifact" => "metadatatypes.html#RelatedArtifact".into(),
        "Identifier" => "datatypes.html#Identifier".into(),
        "SimpleQuantity" => "datatypes.html#SimpleQuantity".into(),
        _ if resource => format!("{}.html", code.to_ascii_lowercase()),
        _ => format!("datatypes.html#{code}"),
    };
    anchor(&format!("{R4}/{page}"), code)
}
fn target(url: &str, jobs: &[Job], base: bool) -> String {
    let key = url.split('|').next().unwrap_or_default();
    if let Some(j) = jobs.iter().find(|j| j.v["url"] == key) {
        let title = if base { "name" } else { "title" };
        return anchor(
            &format!("{}.html", j.stem),
            j.v[title]
                .as_str()
                .or_else(|| j.v["name"].as_str())
                .unwrap_or(key),
        );
    }
    if let Some((href, _)) = dependency(jobs, key) {
        return anchor(&href, key.rsplit('/').next().unwrap());
    }
    if let Some(name) = key.strip_prefix(SD) {
        if name == "SimpleQuantity" {
            return format!(
                "{}{}",
                core(name, false),
                url.split_once('|')
                    .map(|(_, v)| format!(" ({})", esc(v)))
                    .unwrap_or_default()
            );
        }
        return core(name, true);
    }
    if let Some(name) = key.strip_prefix("http://hl7.org/fhir/uv/sdc/StructureDefinition/") {
        return anchor(
            &format!("http://hl7.org/fhir/uv/sdc/STU3/StructureDefinition-{name}.html"),
            name,
        );
    }
    if key.starts_with("http://") || key.starts_with("https://") {
        anchor(key, key)
    } else {
        esc(key)
    }
}

fn extension(
    url: &str,
    expanded: bool,
    jobs: &[Job],
    desc: &mut String,
    cache: &Path,
) -> Option<String> {
    let key = url.split('|').next()?;
    let ext = jobs.iter().find(|j| j.v["url"] == key);
    let definition_data;
    let (href, definition) = if let Some(j) = ext {
        (format!("{}.html", j.stem), j.v)
    } else if let Some((href, file)) = dependency(jobs, key) {
        definition_data = read_json(&file).ok()?;
        if definition_data["url"] != key {
            return None;
        }
        (href, &definition_data)
    } else {
        let (id, package, web) = if let Some(id) = key.strip_prefix(SD) {
            (
                id,
                "hl7.fhir.uv.extensions.r4#5.4.1",
                "http://hl7.org/fhir/extensions/5.4.1",
            )
        } else {
            (
                key.strip_prefix("http://hl7.org/fhir/uv/sdc/StructureDefinition/")?,
                "hl7.fhir.uv.sdc#3.0.0",
                "http://hl7.org/fhir/uv/sdc/STU3",
            )
        };
        if !safe(id) {
            return None;
        }
        definition_data = read_json(
            &cache
                .join(package)
                .join("package")
                .join(format!("StructureDefinition-{id}.json")),
        )
        .ok()?;
        if definition_data["url"] != key {
            return None;
        }
        (
            format!("{web}/StructureDefinition-{id}.html"),
            &definition_data,
        )
    };
    desc.push_str(&format!("<br/>URL: {}", anchor(&href, key)));
    let value =
        rows(&definition["snapshot"]["element"]).find(|v| v["path"] == "Extension.value[x]")?;
    if expanded || value["max"] == "0" {
        return Some("(Complex)".to_string());
    }
    if let Some(url) = value["binding"]["valueSet"].as_str() {
        desc.push_str(&format!(
            "<br/>Binding: {} ({})",
            fragments::link(url, jobs),
            esc(s(&value["binding"]["strength"]))
        ));
    }
    Some(
        rows(&value["type"])
            .map(|ty| one(ty, jobs, false))
            .collect::<Vec<_>>()
            .join(" | "),
    )
}
pub(super) fn one(ty: &Value, jobs: &[Job], choice: bool) -> String {
    let code = rows(&ty["extension"])
        .find(|x| s(&x["url"]).ends_with("/structuredefinition-fhir-type"))
        .and_then(|x| x["valueUrl"].as_str())
        .unwrap_or(s(&ty["code"]));
    let profiles = rows(&ty["profile"])
        .map(|p| target(s(p), jobs, false))
        .collect::<Vec<_>>();
    // Choice children identify the concrete type as well as its constraint.
    let mut t = if choice && code == "Reference" {
        anchor(&format!("{R4}/references.html#Reference"), code)
    } else if choice && !profiles.is_empty() {
        format!("{} ({})", core(code, false), profiles.join(" | "))
    } else if profiles.is_empty() {
        core(code, false)
    } else {
        profiles.join(" | ")
    };
    let targets = rows(&ty["targetProfile"])
        .map(|p| target(s(p), jobs, false))
        .collect::<Vec<_>>();
    if !targets.is_empty() {
        t.push_str(&format!(" ({})", targets.join(" | ")))
    }
    if rows(&ty["extension"]).any(|x| {
        s(&x["url"]).ends_with("/elementdefinition-type-must-support") && x["valueBoolean"] == true
    }) {
        t.push_str(" <b title=\"This type must be supported.\">S</b>");
    }
    t
}

// When a profile further constrains the children of a referenced
// extension, their own rows carry the types and bindings.
fn expanded_extension(sd: &Value, e: &Value) -> bool {
    let Some(id) = e["id"].as_str() else {
        return false;
    };
    let prefix = format!("{id}.");
    rows(&sd["differential"]["element"]).any(|child| s(&child["id"]).starts_with(&prefix))
}

pub(super) fn display(
    sd: &Value,
    e: &Value,
    jobs: &[Job],
    desc: &mut String,
    cache: &Path,
) -> String {
    if !s(&e["path"]).contains('.') {
        return target(s(&sd["baseDefinition"]), jobs, true);
    }
    if e["max"] == "0" {
        return String::new();
    }
    if let Some((_, path)) = s(&e["contentReference"]).split_once('#') {
        let base = path
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        return anchor(&format!("{R4}/{base}.html#{path}"), path);
    }
    if e["type"][0]["code"] == "Extension"
        && let Some(url) = e["type"][0]["profile"][0].as_str()
        && let Some(typ) = extension(url, expanded_extension(sd, e), jobs, desc, cache)
    {
        return typ;
    }
    if e["base"]["path"] == "Bundle.entry.resource"
        && e["type"][0]["profile"].is_null()
        && let Some(code) = e["type"][0]["code"].as_str()
        && code != "Resource"
    {
        return core(code, true);
    }
    rows(&e["type"])
        .map(|ty| one(ty, jobs, false))
        .collect::<Vec<_>>()
        .join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extension_children_belong_to_the_exact_slice() {
        let sd = json!({"differential":{"element":[{"id":"Patient.extension:trial.value[x]"}]}});
        assert!(expanded_extension(
            &sd,
            &json!({"id":"Patient.extension:trial"})
        ));
        assert!(!expanded_extension(
            &sd,
            &json!({"id":"Patient.extension:tri"})
        ));
    }
    #[test]
    fn use_fhir_primitive_and_target_profiles() {
        let id = json!({"code":"http://hl7.org/fhirpath/System.String","extension":[{"url":"http://hl7.org/fhir/StructureDefinition/structuredefinition-fhir-type","valueUrl":"id"}]});
        assert!(one(&id, &[], false).contains("datatypes.html#id"));
        let reference = json!({"code":"Reference","targetProfile":["http://hl7.org/fhir/StructureDefinition/Practitioner|4.0.1"]});
        assert!(one(&reference, &[], true).contains("references.html#Reference"));
        let quantity = json!({"code":"Quantity","profile":["http://hl7.org/fhir/StructureDefinition/SimpleQuantity|4.0.1"]});
        let choice = one(&quantity, &[], true);
        assert!(
            choice.contains("datatypes.html#Quantity")
                && choice.contains("datatypes.html#SimpleQuantity")
        );
        let html = one(&reference, &[], false);
        assert!(html.contains("references.html") && html.contains("practitioner.html"));
    }
}
