use super::*;
use rust_xlsxwriter::{Format, Workbook};
use std::io::Write;
use zip::{ZipWriter, write::SimpleFileOptions};

type Archive = ZipWriter<fs::File>;
fn add(file: &mut Archive, name: &str, contents: &[u8]) -> Result<()> {
    file.start_file(name, SimpleFileOptions::default())?;
    file.write_all(contents)?;
    Ok(())
}
fn spreadsheet(grid: &[Vec<String>]) -> Result<Vec<u8>> {
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    let heading = Format::new().set_bold().set_background_color(0xDDECF7);
    sheet.set_freeze_panes(1, 1)?;
    for (i, row) in grid.iter().enumerate() {
        for (j, cell) in row.iter().enumerate() {
            let col = j as u16;
            if i == 0 {
                sheet.set_column_width(
                    col,
                    if j == 0 || cell == "Definition" {
                        52.0
                    } else {
                        22.0
                    },
                )?;
                sheet.write_string_with_format(0, col, cell, &heading)?;
            } else {
                sheet.write_string(i as u32, col, cell.chars().take(32767).collect::<String>())?;
            }
        }
    }
    if let Some(head) = grid.first() {
        sheet.autofilter(0, 0, grid.len() as u32 - 1, head.len() as u16 - 1)?;
    }
    Ok(workbook.save_to_buffer()?)
}
fn list(fields: &[&str]) -> Vec<String> {
    fields.iter().map(|v| v.to_string()).collect()
}
fn grid(v: &Value) -> Vec<Vec<String>> {
    let mut table = vec![list(&[
        "Id",
        "Path",
        "Slice Name",
        "Min",
        "Max",
        "Must Support?",
        "Is Modifier?",
        "Is Summary?",
        "Type(s)",
        "Short",
        "Definition",
        "Binding Strength",
        "Binding Value Set",
        "Invariants",
    ])];
    for e in rows(&v["snapshot"]["element"]) {
        let mut r = Vec::new();
        for field in [
            "id",
            "path",
            "sliceName",
            "min",
            "max",
            "mustSupport",
            "isModifier",
            "isSummary",
        ] {
            r.push(match &e[field] {
                Value::Null => String::new(),
                Value::String(x) => x.clone(),
                v => v.to_string(),
            });
        }
        r.push(
            rows(&e["type"])
                .map(|t| s(&t["code"]))
                .collect::<Vec<_>>()
                .join(" | "),
        );
        r.extend(list(&[
            s(&e["short"]),
            s(&e["definition"]),
            s(&e["binding"]["strength"]),
            s(&e["binding"]["valueSet"]),
        ]));
        r.push(
            rows(&e["constraint"])
                .map(|c| format!("{}: {}", s(&c["key"]), s(&c["expression"])))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        table.push(r);
    }
    table
}
// This subset uses XPath rules present in R4 and direct unsliced cardinalities.
// Do not treat FHIRPath expressions as XPath or generalize sliced restrictions.
pub(crate) fn schematron(v: &Value) -> String {
    let mut rules = BTreeMap::<String, String>::new();
    for e in rows(&v["snapshot"]["element"]) {
        let id = s(&e["id"]);
        if id.contains(':')
            || id.contains("[x]")
            || !id.split('.').all(|k| safe(k) && !k.contains('.'))
        {
            continue;
        }
        let ctx = format!("f:{}", id.replace('.', "/f:"));
        if let Some((parent, key)) = ctx.rsplit_once('/') {
            for (field, op) in [("min", "&gt;="), ("max", "&lt;=")] {
                if let Some(n) = e[field].as_u64().or_else(|| s(&e[field]).parse().ok())
                    && !(n == 0 && field == "min")
                {
                    rules.entry(parent.into()).or_default().push_str(&format!(
                        "<sch:assert test=\"count({key}) {op} {n}\">{id} {field} {n}</sch:assert>\n"
                    ));
                }
            }
        }
        for c in rows(&e["constraint"]) {
            if let Some(xpath) = c["xpath"].as_str().filter(|v| !v.trim().is_empty()) {
                rules.entry(ctx.clone()).or_default().push_str(&format!(
                    "<sch:assert test=\"{}\">{}: {}</sch:assert>\n",
                    esc(xpath),
                    esc(s(&c["key"])),
                    esc(s(&c["human"]))
                ));
            }
        }
    }
    let mut doc = String::from(
        r#"<sch:schema xmlns:sch="http://purl.oclc.org/dsdl/schematron" queryBinding="xslt2"><sch:title>R4 cardinalities and XPath constraints</sch:title><sch:ns prefix="f" uri="http://hl7.org/fhir"/><sch:ns prefix="h" uri="http://www.w3.org/1999/xhtml"/><sch:pattern>"#,
    );
    for (context, body) in rules {
        doc.push_str(&format!(
            "<sch:rule context=\"{context}\">{body}</sch:rule>"
        ));
    }
    doc + "</sch:pattern></sch:schema>"
}
pub(crate) fn openapi(v: &Value) -> Value {
    let mut paths = json!({});
    for resource in rows(&v["rest"]).flat_map(|r| rows(&r["resource"])) {
        let kind = s(&resource["type"]);
        for interaction in rows(&resource["interaction"]) {
            let code = s(&interaction["code"]);
            let (method, suffix) = match code {
                "read" => ("get", "/{id}"),
                "update" => ("put", "/{id}"),
                "delete" => ("delete", "/{id}"),
                "search-type" => ("get", ""),
                "create" => ("post", ""),
                "patch" => ("patch", "/{id}"),
                _ => continue,
            };
            let mut parameters = Vec::new();
            if !suffix.is_empty() {
                parameters.push(
                    json!({"name":"id","in":"path","required":true,"schema":{"type":"string"}}),
                );
            }
            if code == "search-type" {
                for p in rows(&resource["searchParam"]) {
                    parameters
                        .push(json!({"in":"query","name":p["name"],"schema":{"type":"string"}}));
                }
            }
            paths[format!("/{kind}{suffix}")][method] = json!({"summary":format!("{code} {kind}"),"parameters":parameters,"responses":{"default":{"description":"FHIR response"}}});
        }
    }
    json!({"openapi":"3.0.2","info":{"title":v["title"].as_str().unwrap_or(s(&v["id"])),"version":v["version"].as_str().unwrap_or("draft")},"paths":paths})
}
pub(super) fn generate(out: &Path, jobs: &[Job]) -> Result<()> {
    let archive =
        |name: &str| -> Result<Archive> { Ok(ZipWriter::new(fs::File::create(out.join(name))?)) };
    let mut csvs = archive("csvs.zip")?;
    let mut excels = archive("excels.zip")?;
    let mut sch = archive("schematrons.zip")?;
    let mut observations = vec![list(&OBSERVATION_COLUMNS)];
    for job in jobs {
        let v = job.v;
        if v["resourceType"] == "CapabilityStatement" {
            let name = format!("{}.openapi.json", s(&v["id"]));
            fs::write(out.join(name), serde_json::to_vec_pretty(&openapi(v))?)?;
        }
        if v["resourceType"] != "StructureDefinition" {
            continue;
        }
        let table = grid(v);
        let mut csv = csv::Writer::from_writer(Vec::new());
        for r in &table {
            csv.write_record(r.iter().map(|value| {
                if value.starts_with(['=', '+', '-', '@', '\t', '\r']) {
                    format!("'{value}")
                } else {
                    value.clone()
                }
            }))?;
        }
        if v["type"] == "Observation" {
            observations.push(observation(v));
        }
        for (archive, ext, bytes) in [
            (&mut csvs, "csv", csv.into_inner()?),
            (&mut excels, "xlsx", spreadsheet(&table)?),
            (&mut sch, "sch", schematron(v).into_bytes()),
        ] {
            let name = format!("{}.{ext}", job.stem);
            add(archive, &name, &bytes)?;
            fs::write(out.join(name), bytes)?;
        }
    }
    for zip in [csvs, excels, sch] {
        zip.finish()?;
    }
    if observations.len() > 1 {
        fs::write(
            out.join("observations-summary.xlsx"),
            spreadsheet(&observations)?,
        )?;
    }
    Ok(())
}

/// Summarize local canonical additions/removals and changes to the profile differential.
pub(super) fn compare_versions(out: &Path, cache: &Path, jobs: &[Job], ig: &Value) -> Result<()> {
    let package = s(&ig["packageId"]);
    if !crate::package::token(package) {
        return Ok(());
    }
    for param in rows(&ig["definition"]["parameter"]).filter(|p| p["code"] == "version-comparison")
    {
        let ver = s(&param["value"]);
        if !safe(ver) {
            continue;
        }
        let old = cache.join(format!("{package}#{ver}/package"));
        let index = old.join(".index.json");
        if !index.is_file() {
            continue;
        }
        let previous = read_json(&index)?;
        let mut prior = rows(&previous["files"])
            .filter_map(|f| Some((f["url"].as_str()?, f["filename"].as_str()?)))
            .collect::<BTreeMap<_, _>>();
        let mut html = format!(
            "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><link rel=\"stylesheet\" href=\"../assets/css/bootstrap-fhir.css\"><title>Comparison with {ver}</title><main class=\"container\"><h1>{} compared with {ver}</h1><p>Canonical inventory and profile differential changes</p><table class=\"table\"><thead><tr><th>Artifact</th><th>Change</th></tr></thead><tbody>",
            esc(s(&ig["title"]))
        );
        for job in jobs.iter().filter(|j| !j.example) {
            let Some(url) = job.v["url"].as_str() else {
                continue;
            };
            let change = match prior.remove(url) {
                Some(file)
                    if job.v["resourceType"] == "StructureDefinition"
                        && safe(file)
                        && old.join(file).is_file()
                        && !old.join(file).is_symlink() =>
                {
                    let before = read_json(&old.join(file))?;
                    if before["differential"] == job.v["differential"] {
                        "Same differential"
                    } else {
                        "Differential changed"
                    }
                }
                Some(_) => "Present in both versions",
                None => "Added",
            };
            if job.v["resourceType"] != "ImplementationGuide" {
                html.push_str(&format!(
                    "<tr><td><a href=\"../{}.html\">{}</a></td><td>{change}</td></tr>",
                    job.stem,
                    esc(url)
                ));
            }
        }
        for url in prior.keys() {
            html.push_str(&format!("<tr><td>{}</td><td>Removed</td></tr>", esc(url)));
        }
        html.push_str("</tbody></table></main></html>");
        files::dual(
            out,
            Path::new(&format!("comparison-v{ver}/index.html")),
            html.as_bytes(),
        )?;
    }
    Ok(())
}

pub(super) const OBSERVATION_COLUMNS: [&str; 5] = [
    "Profile Name",
    "Category",
    "Code",
    "Time Types",
    "Value Types",
];
pub(super) fn observation(v: &Value) -> Vec<String> {
    fn codes(v: &Value, out: &mut BTreeSet<String>) {
        if let Some(code) = v["code"].as_str().or_else(|| v.as_str()) {
            out.insert(code.to_owned());
        }
        for coding in rows(&v["coding"]) {
            codes(coding, out);
        }
    }
    let mut cells: [BTreeSet<String>; 4] = Default::default();
    for e in rows(&v["snapshot"]["element"]).filter(|e| e["max"] != "0") {
        let path = s(&e["path"]);
        let Some(col) = [
            "Observation.category",
            "Observation.code",
            "Observation.effective",
            "Observation.value",
        ]
        .iter()
        .position(|p| path.starts_with(p)) else {
            continue;
        };
        if col < 2 {
            if path.ends_with(".system") || path.ends_with(".display") {
                continue;
            }
            if let Some(obj) = e.as_object() {
                for (k, val) in obj {
                    if k.starts_with("fixed") || k.starts_with("pattern") {
                        codes(val, &mut cells[col]);
                    }
                }
            }
        } else if path.matches('.').count() == 1 {
            for ty in rows(&e["type"]) {
                cells[col].insert(s(&ty["code"]).into());
            }
        }
    }
    let mut row = vec![v["title"].as_str().unwrap_or(s(&v["id"])).to_owned()];
    row.extend(cells.map(|x| x.into_iter().collect::<Vec<_>>().join(" | ")));
    row
}
