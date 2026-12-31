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
    manifest
        .as_object_mut()
        .unwrap()
        .retain(|_, v| !v.is_null());
    Ok(manifest)
}

// Match the implicit package dependencies in the pinned R4 reference build.
// Only the emitted guide changes. Authored inputs stay untouched.
fn packaged_guide(p: &Project) -> Result<Value> {
    let mut guide = p.guide.clone();
    if p.report.template == "fhir2.base.template#1.1.1" && guide["language"].is_null() {
        guide["language"] = json!("en");
    }
    if guide["dependsOn"].is_null() {
        guide["dependsOn"] = json!([])
    }
    let deps = guide["dependsOn"]
        .as_array_mut()
        .context("invalid dependsOn")?;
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
            deps.push(json!({"uri":uri,"packageId":name,"version":version}));
        }
    }
    Ok(guide)
}

pub fn write(p: &Project, out: &Path, now: DateTime<Utc>) -> Result<()> {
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
    let inputs = p.resources.iter().map(|(key, r)| {
        let example = matches!(p.declared.get(key), Some(Declaration::Example(_)))
            || (!p.declared.contains_key(key) && r.file.contains("/examples/"));
        (&r.data, &r.file, example)
    });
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
            let mut row = json!({"filename":filename});
            for c in &COLUMNS[1..] {
                if let Some(s) = r[*c].as_str() {
                    row[*c] = json!(s)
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
        for issue in p.report.issues.iter().filter(|i| i.file == *file) {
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
    archive.json("other/spec.internals",&json!({"npm-name":ig["packageId"],"ig-version":"4.0.1",
        "tool-version":env!("CARGO_PKG_VERSION"),"tool-build":"igpub","webUrl":canonical,
        "date":now.format("%Y-%m-%d").to_string(),"date-time":now.format("%Y%m%d%H%M%S%z").to_string(),
        "paths":paths,"pages":{},"targets":[],"images":[]}))?;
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
    fs::write(
        out.join("package.manifest.json"),
        serde_json::to_vec_pretty(&json!({
        "name":ig["packageId"],"version":ig["version"],"fhirVersion":["4.0.1"],"date":date}))?,
    )?;
    Ok(())
}
