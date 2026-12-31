use crate::project::{Declaration, Project};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use flate2::{Compression, write::GzEncoder};
use rusqlite::{Connection, params_from_iter};
use serde_json::{Value, json};
use std::{fs, path::Path};

const COLUMNS: [&str; 11] = [
    "filename",
    "resourceType",
    "id",
    "url",
    "version",
    "kind",
    "type",
    "supplements",
    "content",
    "valueSet",
    "derivation",
];

fn index_db(out: &Path, files: &[Value]) -> Result<Vec<u8>> {
    let db = out.join(".index.db");
    let mut conn = Connection::open(&db)?;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE ResourceList (
    FileName nvarchar NOT NULL PRIMARY KEY, ResourceType nvarchar NOT NULL,
    Id nvarchar, Url nvarchar, Version nvarchar, Kind nvarchar, Type nvarchar,
    Supplements nvarchar, Content nvarchar, ValueSet nvarchar, Derivation nvarchar
    )",
    )?;
    for row in files {
        tx.execute(
            "INSERT INTO ResourceList VALUES (?,?,?,?,?,?,?,?,?,?,?)",
            params_from_iter(COLUMNS.map(|c| row[c].as_str())),
        )?;
    }
    tx.commit()?;
    drop(conn);
    let bytes = fs::read(&db)?;
    fs::remove_file(db)?;
    Ok(bytes)
}

struct Package(tar::Builder<GzEncoder<fs::File>>);
impl Package {
    fn bytes(&mut self, name: &str, bytes: &[u8]) -> Result<()> {
        let mut header = tar::Header::new_ustar();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        self.0
            .append_data(&mut header, format!("package/{name}"), bytes)?;
        Ok(())
    }
    fn json(&mut self, name: &str, data: &Value) -> Result<()> {
        self.bytes(name, &serde_json::to_vec(data)?)
    }
}

pub fn token(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
}

// Explicit apply-* parameters also cover canonical resources used as examples.
pub fn inherit_metadata(project: &mut Project, now: DateTime<Utc>) {
    let guide = &project.guide;
    let apply = guide
        .pointer("/definition/parameter")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|p| p["value"] == "true")
        .filter_map(|p| p["code"].as_str()?.strip_prefix("apply-"))
        .collect::<std::collections::BTreeSet<_>>();
    for (key, r) in &mut project.resources {
        let example = matches!(project.declared.get(key), Some(Declaration::Example(_)))
            || r.file.contains("/examples/");
        let resource = &mut r.data;
        if !matches!(
            resource["resourceType"].as_str(),
            Some(
                "ActivityDefinition"
                    | "CapabilityStatement"
                    | "ChargeItemDefinition"
                    | "CodeSystem"
                    | "CompartmentDefinition"
                    | "ConceptMap"
                    | "EffectEvidenceSynthesis"
                    | "EventDefinition"
                    | "Evidence"
                    | "EvidenceVariable"
                    | "ExampleScenario"
                    | "GraphDefinition"
                    | "ImplementationGuide"
                    | "Library"
                    | "Measure"
                    | "MessageDefinition"
                    | "OperationDefinition"
                    | "PlanDefinition"
                    | "Questionnaire"
                    | "ResearchDefinition"
                    | "ResearchElementDefinition"
                    | "RiskEvidenceSynthesis"
                    | "SearchParameter"
                    | "StructureDefinition"
                    | "StructureMap"
                    | "TerminologyCapabilities"
                    | "TestScript"
                    | "ValueSet"
            )
        ) {
            continue;
        }
        if !example {
            for ext in guide["extension"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|e| matches!(e["url"].as_str(), Some(crate::qa::WG | crate::qa::STATUS)))
            {
                if resource["extension"].is_null() {
                    resource["extension"] = json!([]);
                }
                if let Some(list) = resource["extension"].as_array_mut()
                    && !list.iter().any(|e| e["url"] == ext["url"])
                {
                    list.push(ext.clone());
                }
            }
        }
        for field in [
            "version",
            "publisher",
            "contact",
            "jurisdiction",
            "copyright",
        ] {
            if (apply.contains(field)
                || ((field == "copyright" || !example) && resource.get(field).is_none()))
                && let Some(default) = guide.get(field)
            {
                if field == "copyright"
                    && matches!(
                        resource["resourceType"].as_str(),
                        Some("SearchParameter" | "OperationDefinition")
                    )
                {
                    let kind = resource["resourceType"].as_str().unwrap();
                    let url = format!(
                        "http://hl7.org/fhir/5.0/StructureDefinition/extension-{kind}.copyright"
                    );
                    if resource["extension"].is_null() {
                        resource["extension"] = json!([]);
                    }
                    if let Some(list) = resource["extension"].as_array_mut()
                        && !list.iter().any(|e| e["url"] == url)
                    {
                        list.push(json!({"url":url,"valueMarkdown":default}));
                    }
                } else {
                    resource[field] = default.clone();
                }
            }
        }
        if !example && resource.get("date").is_none() {
            resource["date"] = json!(now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        }
    }
}

fn maintainers(ig: &Value) -> Vec<Value> {
    let mut result = vec![];
    for contact in ig["contact"].as_array().into_iter().flatten() {
        let mut entry = json!({});
        if let Some(name) = contact["name"].as_str() {
            entry["name"] = json!(name);
        }
        for point in contact["telecom"].as_array().into_iter().flatten() {
            if let Some(system @ ("url" | "email")) = point["system"].as_str()
                && let Some(value) = point["value"].as_str()
            {
                entry[system] = json!(value);
            }
        }
        if entry != json!({}) {
            result.push(entry);
        }
    }
    result
}

fn metadata(ig: &Value, date: &str) -> Result<Value> {
    let name = ig["packageId"].as_str().context("missing packageId")?;
    let version = ig["version"].as_str().context("missing version")?;
    ensure!(
        token(name) && token(version),
        "invalid package name/version"
    );
    let id = ig["id"].as_str().context("missing guide id")?;
    let canonical = ig["url"]
        .as_str()
        .and_then(|u| u.strip_suffix(&format!("/ImplementationGuide/{id}")))
        .context("expected guide URL ending in /ImplementationGuide/{id}")?;
    let url = url::Url::parse(canonical)?;
    ensure!(
        matches!(url.scheme(), "https" | "http")
            && url.query().is_none()
            && url.fragment().is_none(),
        "invalid guide canonical"
    );
    let mut deps = json!({"hl7.fhir.r4.core":"4.0.1"});
    for dep in ig["dependsOn"].as_array().into_iter().flatten() {
        let package = dep["packageId"]
            .as_str()
            .context("missing dependency packageId")?;
        let v = dep["version"]
            .as_str()
            .context("missing dependency version")?;
        ensure!(
            package != name && (package != "hl7.fhir.r4.core" || v == "4.0.1"),
            "invalid dependency {package}#{v}"
        );
        deps[package] = json!(v);
    }
    let mut manifest = json!({"name":name,"version":version,"tools-version":3,"type":"IG",
        "date":date,"license":ig["license"],"canonical":canonical,"notForPublication":true,
        "url":canonical,"title":ig.get("title").unwrap_or(&ig["name"]),"description":ig["description"],
        "fhirVersions":["4.0.1"],"dependencies":deps,"author":ig["publisher"],
        "directories":{"lib":"package","example":"examples"}});
    let contacts = maintainers(ig);
    if !contacts.is_empty() {
        manifest["maintainers"] = json!(contacts);
    }
    if let Some(coding) = ig.pointer("/jurisdiction/0/coding/0")
        && let (Some(system), Some(code)) = (coding["system"].as_str(), coding["code"].as_str())
    {
        manifest["jurisdiction"] = json!(format!("{system}#{code}"));
    }
    manifest
        .as_object_mut()
        .unwrap()
        .retain(|_, v| !v.is_null());
    Ok(manifest)
}

// Match the implicit package dependencies in the pinned R4 reference build.
// Only the emitted guide changes. Authored inputs stay untouched.
pub(crate) fn packaged_guide(p: &Project) -> Result<Value> {
    let mut guide = p.guide.clone();
    if guide["language"].is_null() {
        let language = guide
            .pointer("/definition/parameter")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|param| param["code"] == "i18n-default-lang")
            .and_then(|param| param["value"].as_str())
            .unwrap_or("en");
        guide["language"] = json!(language);
    }
    if guide["dependsOn"].is_null() {
        guide["dependsOn"] = json!([])
    }
    let deps = guide["dependsOn"]
        .as_array_mut()
        .context("invalid dependsOn")?;
    let mut implicit = Vec::new();
    for (name, version, uri) in [
        (
            "hl7.terminology.r4",
            "7.6.0",
            "http://terminology.hl7.org/ImplementationGuide/hl7.terminology",
        ),
        (
            "hl7.fhir.uv.extensions.r4",
            "5.4.1",
            "http://hl7.org/fhir/extensions/ImplementationGuide/hl7.fhir.uv.extensions",
        ),
    ] {
        if !deps.iter().any(|d| d["packageId"] == name) && name != p.guide["packageId"] {
            implicit.push(json!({"uri":uri,"packageId":name,"version":version}));
        }
    }
    deps.splice(..0, implicit);
    Ok(guide)
}

pub fn write(p: &Project, out: &Path, now: DateTime<Utc>, site: bool) -> Result<()> {
    let ig = &packaged_guide(p)?;
    let date = now.format("%Y%m%d%H%M%S").to_string();
    let manifest = metadata(ig, &date)?;
    let canonical = manifest["canonical"].as_str().unwrap();
    let mut archive = Package(tar::Builder::new(GzEncoder::new(
        fs::File::create(out.join("package.tgz"))?,
        Compression::default(),
    )));
    archive.json("package.json", &manifest)?;
    let mut files = vec![];
    let mut paths = json!({});
    let mut summary = json!({});
    let mut entries = vec![];
    let mut inputs: Vec<_> = p
        .resources
        .iter()
        .map(|(key, r)| {
            let example = matches!(p.declared.get(key), Some(Declaration::Example(_)))
                || (!p.declared.contains_key(key) && r.file.contains("/examples/"));
            (&r.data, &r.file, example)
        })
        .collect();
    inputs.sort_by_key(|(_, file, _)| *file);
    for (r, file, example) in std::iter::once((ig, &p.report.guide, false)).chain(inputs) {
        let kind = r["resourceType"].as_str().context("missing resourceType")?;
        let id = r["id"].as_str().context("missing id")?;
        ensure!(
            !kind.is_empty()
                && kind.bytes().all(|b| b.is_ascii_alphabetic())
                && token(id)
                && id.len() <= 64,
            "unsafe resource identity in {file}"
        );
        let key = format!("{kind}/{id}");
        ensure!(summary.get(&key).is_none(), "duplicate resource {key}");
        let stem = format!("{kind}-{id}");
        let filename = format!("{stem}.json");
        if example {
            archive.json(&format!("examples/{filename}"), r)?;
        } else {
            archive.json(&filename, r)?;
            if site {
                match kind {
                    "StructureDefinition" => archive.bytes(
                        &format!("xml/{stem}.sch"),
                        crate::site::schematron(r).as_bytes(),
                    )?,
                    "CapabilityStatement" => archive.json(
                        &format!("openapi/{id}.openapi.json"),
                        &crate::site::openapi(r),
                    )?,
                    _ => (),
                }
            }
            let mut row = json!({"filename":filename});
            for c in &COLUMNS[1..] {
                if let Some(s) = r[*c].as_str() {
                    row[*c] = json!(s)
                } else if let Some(b) = r[*c].as_bool() {
                    row[*c] = json!(b.to_string())
                }
            }
            files.push(row);
        }
        let page = if file == &p.report.guide {
            "index.html".to_owned()
        } else {
            format!("{stem}.html")
        };
        let url = r["url"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{canonical}/{key}"));
        ensure!(paths.get(&url).is_none(), "duplicate canonical {url}");
        paths[&url] = json!(page);
        if let Some(v) = r["version"].as_str() {
            paths[format!("{url}|{v}")] = json!(page)
        }
        let mut issues = vec![];
        let mut errors = 0;
        // Publisher-level OID checks and informational hints are not resource errors.
        for issue in p.report.issues.iter().filter(|i| {
            i.file == *file
                && !matches!(i.code.as_str(), "missing-oid" | "missing-description")
                && i.severity != "information"
        }) {
            errors += usize::from(issue.severity == "error");
            let code = if issue.severity == "warning" {
                "business-rule"
            } else {
                "invalid"
            };
            let mut item = json!({"severity":issue.severity,"code":code,"diagnostics":issue.message,"details":{"text":issue.code}});
            if !issue.path.is_empty() {
                item["location"] = json!([issue.path])
            }
            issues.push(item);
        }
        summary[key] = json!({"errors":errors,"warnings":issues.len()-errors});
        if !issues.is_empty() {
            let oid = if stem.len() <= 64 {
                stem
            } else {
                format!("outcome-{}", entries.len())
            };
            entries.push(
                json!({"fullUrl":format!("{canonical}/OperationOutcome/{oid}"),
                "resource":{"resourceType":"OperationOutcome","id":oid,"issue":issues}}),
            );
        }
    }
    let mut targets = std::collections::BTreeSet::from(["searchform.html"]);
    let mut pages = Vec::new();
    if let Some(page) = ig.pointer("/definition/page") {
        pages.push(page);
        targets.insert("artifacts.html");
    }
    while let Some(page) = pages.pop() {
        if let Some(url) = page["nameUrl"].as_str() {
            targets.insert(url);
        }
        pages.extend(page["page"].as_array().into_iter().flatten());
    }
    archive.json("other/spec.internals",&json!({"npm-name":ig["packageId"],"ig-version":"4.0.1",
        "tool-version":env!("CARGO_PKG_VERSION"),"tool-build":"igpub","webUrl":canonical,
        "date":now.format("%Y-%m-%d").to_string(),"date-time":now.format("%Y%m%d%H%M%S%z").to_string(),
        "paths":paths,"pages":{},"targets":targets,"images":[]}))?;
    archive.json("other/validation-summary.json", &summary)?;
    let mut bundle =
        json!({"resourceType":"Bundle","type":"collection","timestamp":now.to_rfc3339()});
    if !entries.is_empty() {
        bundle["entry"] = json!(entries)
    }
    archive.json("other/validation-oo.json", &bundle)?;
    archive.json(".index.json", &json!({"index-version":2,"files":files}))?;
    archive.bytes(".index.db", &index_db(out, &files)?)?;
    archive.0.into_inner()?.finish()?.sync_all()?;
    let mut summary =
        json!({"name":ig["packageId"],"version":ig["version"],"fhirVersion":["4.0.1"],"date":date});
    if let Some(jurisdiction) = manifest.get("jurisdiction") {
        summary["jurisdiction"] = jurisdiction.clone();
    }
    fs::write(
        out.join("package.manifest.json"),
        serde_json::to_vec_pretty(&summary)?,
    )?;
    Ok(())
}
