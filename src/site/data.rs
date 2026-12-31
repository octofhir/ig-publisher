use super::*;
type Chapters = Vec<(String, bool)>;
fn chapters(
    node: &Value,
    label: &str,
    parent: &str,
    data: &mut Value,
    list: &mut Chapters,
) -> Result<()> {
    let name = s(&node["nameUrl"]);
    ensure!(
        safe(name) && name.ends_with(".html"),
        "expected flat HTML page, got {name}"
    );
    let title = s(&node["title"]);
    let crumb = format!("{parent}<li><b>{}</b></li>", esc(title));
    let base = if label.is_empty() {
        "0.0".to_string()
    } else if node["page"].is_array() {
        format!("{label}.0")
    } else {
        label.into()
    };
    data["pages"][name] = json!({"title":title,"titlelang":{"en":title},"label":base,"breadcrumblang":{"en":crumb},"translated":{"en":true}});
    list.push((name.into(), node["generation"] == "markdown"));
    let parent = format!(
        "{parent}<li><a href='{name}'><b>{}</b></a></li>",
        esc(title)
    );
    for (i, child) in rows(&node["page"]).enumerate() {
        let n = if label.is_empty() {
            (i + 1).to_string()
        } else {
            format!("{label}.{}", i + 1)
        };
        chapters(child, &n, &parent, data, list)?;
    }
    Ok(())
}
fn import(root: &Path, data: &mut Value) -> Result<()> {
    let dir = root.join("input/data");
    ensure!(
        !dir.exists() || dir.canonicalize()?.starts_with(root),
        "outside project"
    );
    for path in files::tree(&dir)? {
        let key = path.file_stem().unwrap().to_string_lossy();
        let file = dir.join(&path);
        let value = match path.extension().and_then(|v| v.to_str()) {
            Some("yml" | "yaml") => yaml_serde::from_str(&fs::read_to_string(file)?)?,
            Some("json") => read_json(&file)?,
            Some("csv") => {
                let mut csv = csv::ReaderBuilder::new().flexible(true).from_path(file)?;
                let headers = csv.headers()?.clone();
                let mut list = Vec::new();
                for row in csv.records() {
                    let row = row?;
                    let mut obj = json!({});
                    for (k, v) in headers.iter().zip(row.iter()) {
                        obj[k] = json!(v)
                    }
                    list.push(obj)
                }
                Value::Array(list)
            }
            _ => continue,
        };
        data[&*key] = value;
    }
    Ok(())
}
fn group<'a>(job: &Job<'a>) -> (usize, &'a str, &'static str) {
    if job.example {
        return (11, "Example", "-ex-example");
    }
    match s(&job.v["resourceType"]) {
        "CapabilityStatement" => (1, "CapabilityStatement", "-dyn-capabilitystatement"),
        "OperationDefinition" => (2, "OperationDefinition", "-dyn-operationdefinition"),
        "SearchParameter" => (3, "SearchParameter", "-dyn-searchparameter"),
        "StructureDefinition" if job.v["abstract"] == true => {
            (4, "AbstractProfile", "-str-abstractprofile")
        }
        "StructureDefinition" if job.v["type"] == "Extension" => (7, "Extension", "-str-extension"),
        "StructureDefinition" if job.v["kind"] == "complex-type" => {
            (6, "DataType", "-str-datatype")
        }
        "StructureDefinition" => (5, "ResourceProfile", "-str-profile"),
        "ValueSet" => (8, "ValueSet", "-term-valueset"),
        "CodeSystem" => (9, "CodeSystem", "-term-codesystem"),
        "ConceptMap" => (10, "ConceptMap", "-map-conceptmap"),
        other => (12, other, ""),
    }
}

// The HL7 artifacts table emits consecutive numeric anchors, skipping empty groups.
pub(super) fn menu(mut xml: String, data: &Value) -> String {
    let mut last = None;
    for row in rows(&data["artifactsTable"]) {
        let pos = &row["groupingPos"];
        if last == Some(pos) {
            continue;
        }
        last = Some(pos);
        let name = s(&row["groupingName"]);
        let label = s(&data["stringsArtifacts"]["en"][format!("{name}Name")]);
        let slug = label
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("-")
            .to_lowercase();
        if !slug.is_empty() {
            for quote in ['\'', '"'] {
                xml = xml.replace(
                    &format!("href={quote}artifacts.html#{slug}{quote}"),
                    &format!("href={quote}artifacts.html#{pos}{quote}"),
                );
            }
        }
    }
    xml
}
pub(super) fn context(
    p: &Project,
    jobs: &[Job],
    root: &Path,
    cache: &Path,
    now: DateTime<Utc>,
) -> Result<(Value, Parts, Chapters)> {
    let ig = &p.guide;
    let mut d = json!({});
    import(root, &mut d)?;
    if d["ig"].is_null() {
        d["ig"] = ig.clone();
    }
    for name in ["stringsBase", "stringsArtifacts"] {
        d[name] = read_json(&cache.join(BASE).join(format!("translations/{name}.json")))?;
    }
    let mut info = json!({"shownav":"N","releaselabel":"","excludejson":"N","excludexml":"N","excludettl":"N","excludemap":"N","oldartifacts":"N","openehr":"N","fmm-definition":"http://hl7.org/fhir/versions.html#maturity"});
    for (code, value) in parameters(ig) {
        if matches!(
            code,
            "copyrightyear"
                | "releaselabel"
                | "shownav"
                | "toggle-changes"
                | "old-artifacts"
                | "excludejson"
                | "excludexml"
                | "excludettl"
                | "excludemap"
        ) {
            info[code.replace('-', "")] = json!(value);
        }
    }
    let canonical = s(&ig["url"])
        .split("/ImplementationGuide/")
        .next()
        .unwrap_or_default();
    d["fhir"] = json!({"ig":ig,"canonical":canonical,"igId":ig["id"],"igVer":ig["version"],"packageId":ig["packageId"],"version":"4.0.1","path":"http://hl7.org/fhir/R4/","genDate":now.to_rfc2822(),"releaseLabellang":{"en":info["releaselabel"]}});
    d["fhir"]["ig"]["titlelang"] = json!({"en":ig["title"]});
    for dep in rows(&ig["dependsOn"]) {
        let key = s(&dep["packageId"]).replace(['.', '-'], "");
        let id = s(&dep["packageId"]);
        let version = s(&dep["version"]);
        if crate::package::token(id) && crate::package::token(version) {
            let meta = read_json(&cache.join(format!("{id}#{version}/package/package.json"))).ok();
            if let Some(url) = meta
                .as_ref()
                .and_then(|m| m["url"].as_str())
                .filter(|url| url.starts_with("http://") || url.starts_with("https://"))
            {
                d["fhir"]["ver"][key] = json!(url.trim_end_matches('/'));
            }
        }
        let name = s(&dep["packageId"]).replace(['.', '-'], "_");
        if let Some((url, _)) = s(&dep["uri"]).split_once("/ImplementationGuide/") {
            d["fhir"][name] = json!(url);
        }
    }
    d["info"] = info;
    d["languages"] = json!({"defLang":"en","langs":[{"code":"en","display":"English"}]});
    let mut list = Vec::new();
    let mut tree = ig["definition"]["page"].clone();
    if tree.is_null() {
        tree = json!({"nameUrl":"toc.html","title":"Table of Contents","page":[{"nameUrl":"index.html","title":"Home","generation":"markdown"}]});
    }
    if tree["page"].is_null() {
        tree["page"] = json!([]);
    }
    let children = tree["page"].as_array_mut().context("invalid page tree")?;
    if !children.iter().any(|n| n["nameUrl"] == "artifacts.html") {
        children.push(json!({"nameUrl":"artifacts.html","title":"Artifacts Summary"}));
    }
    chapters(&tree, "", "", &mut d, &mut list)?;
    let prefix = s(&d["pages"]["artifacts.html"]["label"])
        .trim_end_matches(".0")
        .to_string();
    let mut toc = String::from("<ul>");
    for (file, _) in &list {
        let item = &d["pages"][file];
        toc.push_str(&format!(
            "<li><a href=\"{file}\">{} {}</a></li>",
            s(&item["label"]),
            esc(s(&item["title"]))
        ));
    }
    let declared = rows(&ig["definition"]["resource"])
        .map(|r| (s(&r["reference"]["reference"]), r))
        .collect::<BTreeMap<_, _>>();
    let mut artifacts = Vec::new();
    let mut sorted = Vec::new();
    for job in jobs {
        let v = job.v;
        let kind = s(&v["resourceType"]);
        let id = s(&v["id"]);
        let key = format!("{kind}/{id}");
        let r = declared.get(&key[..]).copied().unwrap_or(&Value::Null);
        let title = [&r["name"], &v["title"], &v["name"]]
            .into_iter()
            .find_map(Value::as_str)
            .unwrap_or(id);
        let path = if kind == "ImplementationGuide" {
            "index.html".into()
        } else {
            format!("{}.html", job.stem)
        };
        let mut row = json!({"path":path,"title":title,"titlelang":{"en":title},"history":false});
        for field in [
            "url",
            "version",
            "name",
            "status",
            "experimental",
            "date",
            "copyright",
            "type",
            "kind",
            "abstract",
            "derivation",
            "publisher",
            "description",
            "purpose",
        ] {
            if let Some(value) = v.get(field).filter(|v| !v.is_array() && !v.is_object()) {
                row[field] = value.clone();
                row[format!("{field}lang")] = json!({"en":value});
            }
        }
        if let Some(description) = v["description"].as_str().or(r["description"].as_str()) {
            row["descriptionHtml"] = json!(maki_site::markdown(description));
        }
        if kind == "StructureDefinition" {
            let base = s(&v["baseDefinition"]);
            let name = base.rsplit('/').next().unwrap_or_default();
            let link = if base.starts_with(canonical) {
                format!("StructureDefinition-{name}.html")
            } else {
                format!("http://hl7.org/fhir/R4/{}.html", name.to_lowercase())
            };
            row["base"] = json!(base);
            row["basename"] = json!(name);
            row["basepath"] = json!(link);
            d["structuredefinitions"][id] = row.clone();
        }
        if v["title"].is_null() {
            row.as_object_mut().unwrap().remove("titlelang");
            row.as_object_mut().unwrap().remove("title");
        }
        row["status"] = json!({"class":"colsi","owner":v["publisher"],"link":v["contact"][0]["telecom"][0]["value"],"status":v["status"]});
        if v["jurisdiction"][0]["coding"][0]["code"] == "US" {
            row["jurisdictions"] = json!([{"name":"United States of America"}]);
        }
        d["resources"][&key] = row;
        let metadata = json!({"type":kind,"example":job.example});
        d["artifacts"][&path] = metadata.clone();

        if kind != "ImplementationGuide" {
            sorted.push((group(job), title, key, path, job));
        }
    }
    sorted.sort_by_cached_key(|(g, t, ..)| (*g, t.to_lowercase()));
    let mut previous = None;
    let mut pos = 0;
    for (i, ((_, group, gid), title, key, path, job)) in sorted.into_iter().enumerate() {
        if previous != Some(group) {
            pos += 1;
            previous = Some(group);
        }
        let gid = if gid.is_empty() {
            format!("-dyn-{}", group.to_lowercase())
        } else {
            gid.to_owned()
        };
        let label = format!("{prefix}.{}", i + 1);
        let kind = s(&job.v["resourceType"]);
        artifacts.push(json!({"groupingPos":pos,"groupingName":group,"groupingId":gid,"type":kind,"url":path,"id":job.v["id"],"ref":key,"title":{"src":title}}));
        toc.push_str(&format!(
            "<li><a href=\"{path}\">{label} {}</a></li>",
            esc(title)
        ));
        let mut examples = Vec::new();
        if kind == "StructureDefinition" {
            let url = s(&job.v["url"]);
            for (ref_, r) in &declared {
                if s(&r["exampleCanonical"]).split('|').next() == Some(url) {
                    examples.push(json!({"url":format!("{}.html",ref_.replace('/',"-")),"titlelang":{"en":r["name"]}}));
                }
            }
        }
        for page in &job.pages {
            let crumb = format!(
                "<li><a href='toc.html'><b>Table of Contents</b></a></li><li><a href='artifacts.html'><b>Artifacts Summary</b></a></li><li><b>{}</b></li>",
                esc(title)
            );
            if page.file.ends_with(".history.html")
                || (page.layout == "layout-profile-examples.html" && examples.is_empty())
            {
                continue;
            }
            let suffix = if !page.fmt.is_empty() {
                format!(" - {} Representation", page.fmt.to_uppercase())
            } else {
                String::new()
            };
            let mut entry = json!({"titlelang":{"en":format!("{title}{suffix}")},"label":label,"breadcrumblang":{"en":crumb}});
            if page.file == path {
                entry["examples"] = json!(examples);
                for tag in ["intro", "notes"] {
                    for ext in ["md", "xml"] {
                        let file = format!("{}-{tag}.{ext}", job.stem);
                        if ["input/intro-notes", "input/pagecontent"]
                            .iter()
                            .any(|dir| root.join(dir).join(&file).is_file())
                        {
                            entry[tag] = json!(file);
                            entry[format!("{tag}-type")] = json!(ext);
                        }
                    }
                }
            }
            d["pages"][&page.file] = entry;
        }
    }
    d["artifactsTable"] = Value::Array(artifacts);
    toc.push_str("</ul>");
    let parts = BTreeMap::from([("en/toc.xml".into(), toc)]);
    Ok((json!({"data":d}), parts, list))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_maps_translated_category_to_present_anchor() {
        let data = json!({"stringsArtifacts":{"en":{"ConceptMapName":"Terminology: Concept Maps"}},"artifactsTable":[{"groupingPos":2,"groupingName":"ConceptMap"}]});
        let xml = r#"<a href="artifacts.html#terminology-concept-maps">Maps</a><a href="artifacts.html#other">Other</a>"#;
        assert_eq!(
            menu(xml.into(), &data),
            xml.replace("terminology-concept-maps", "2")
        );
    }
}
