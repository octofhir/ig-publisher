use super::*;
pub(super) fn guide(jobs: &[Job], parts: &mut Parts, ig: &Value) {
    let mut deps = String::from("<table class=\"grid\"><tr><th>Package</th><th>Version</th></tr>");
    for dep in rows(&ig["dependsOn"]) {
        deps.push_str(&format!(
            "<tr><td>{}</td><td>{}</td></tr>",
            esc(s(&dep["packageId"])),
            esc(s(&dep["version"]))
        ));
    }
    parts.insert(
        "dependency-table.xhtml".into(),
        deps.as_str().to_owned() + "</table>",
    );
    parts.insert(
        "cross-version-analysis.xhtml".into(),
        format!("Built for FHIR {}.", esc(s(&ig["fhirVersion"][0]))),
    );
    parts.insert(
        "globals-table.xhtml".into(),
        if ig["global"].is_array() {
            esc(&ig["global"].to_string())
        } else {
            "No global profiles declared.".into()
        },
    );
    let notices = jobs
        .iter()
        .filter_map(|j| j.v["copyright"].as_str())
        .collect::<BTreeSet<_>>();
    parts.insert(
        "ip-statements.xhtml".into(),
        notices
            .into_iter()
            .map(|c| format!("<p>{}</p>", esc(c)))
            .collect(),
    );
    let observations = jobs
        .iter()
        .filter(|j| j.v["resourceType"] == "StructureDefinition" && j.v["type"] == "Observation")
        .map(|j| {
            let cells = downloads::observation(j.v);
            row(&[
                &format!("<a href=\"{}.html\">{}</a>", j.stem, esc(&cells[0])),
                &esc(&cells[1]),
                &esc(&cells[2]),
                &esc(&cells[3]),
                &esc(&cells[4]),
            ])
        })
        .collect::<Vec<_>>();
    parts.insert(
        "summary-observations.xhtml".into(),
        table(&downloads::OBSERVATION_COLUMNS, &observations),
    );
    for (kind, fragment) in [
        ("CapabilityStatement", "list-capabilitystatements"),
        ("OperationDefinition", "list-simple-operationdefinitions"),
        ("ConceptMap", "list-simple-conceptmaps"),
    ] {
        let mut list = String::new();
        for job in jobs.iter().filter(|j| j.v["resourceType"] == kind) {
            list.push_str(&format!(
                "<li><a href=\"{}.html\">{}</a> {}</li>",
                job.stem,
                esc(job.v["title"].as_str().unwrap_or(&job.stem)),
                esc(s(&job.v["description"]))
            ));
        }
        parts.insert(format!("{fragment}.xhtml"), list);
    }
}

fn table(head: &[&str], rows: &[String]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    format!(
        "<table class=\"grid\" data-fhir=\"generated\"><thead><tr>{}</tr></thead><tbody>{}</tbody></table>",
        head.iter()
            .map(|h| format!("<th>{h}</th>"))
            .collect::<String>(),
        rows.join("\n")
    )
}
fn row(cols: &[&str]) -> String {
    format!(
        "<tr>{}</tr>",
        cols.iter()
            .map(|s| format!("<td>{s}</td>"))
            .collect::<String>()
    )
}
fn link(url: &str, jobs: &[Job]) -> String {
    let key = url.split('|').next().unwrap_or_default();
    if let Some(j) = jobs.iter().find(|j| j.v["url"] == key) {
        return format!(
            "<a href=\"{}.html\">{}</a>",
            j.stem,
            esc(j.v["title"].as_str().unwrap_or(key))
        );
    }
    if key.starts_with("https://") || key.starts_with("http://") {
        return format!("<a href=\"{}\">{}</a>", esc(key), esc(url));
    }
    esc(url)
}
fn profile(job: &Job, jobs: &[Job], parts: &mut Parts) {
    let v = job.v;
    let diff = rows(&v["differential"]["element"])
        .map(|e| s(&e["id"]))
        .collect::<BTreeSet<_>>();
    let snapshot = &v["snapshot"]["element"];
    let mut maps = Vec::new();
    let mut add = |name: &str, html: String| {
        parts.insert(format!("{}-{name}-en.xhtml", job.stem), html);
    };
    for (scope, suffix, dict) in [
        ("snapshot", "", ""),
        ("diff", "-diff", "-diff"),
        ("snapshot-by-key", "-key", "-key"),
    ] {
        let mut elements = Vec::new();
        let mut bindings = Vec::new();
        let mut invariants = Vec::new();
        let mut definitions = Vec::new();
        for e in rows(snapshot) {
            let key = s(&e["id"]);
            let ms = e["mustSupport"] == true;
            if scope != "snapshot"
                && !diff.contains(key)
                && (scope == "diff" || (!ms && e["min"] == 0))
            {
                continue;
            }
            let id = esc(key);
            let card = format!("{}..{}", e["min"], esc(s(&e["max"])));
            let flags = format!(
                "{}{}{}{}",
                if ms {
                    "<b title=\"Must Support\">S</b> "
                } else {
                    ""
                },
                if e["isModifier"] == true { "?! " } else { "" },
                if e["isSummary"] == true { "Σ " } else { "" },
                if e["constraint"].is_array() { "C" } else { "" }
            );
            let mut types = Vec::new();
            for ty in rows(&e["type"]) {
                let mut t = esc(s(&ty["code"]));
                for url in rows(&ty["profile"]).chain(rows(&ty["targetProfile"])) {
                    t.push_str(&format!(" ({})", link(s(url), jobs)));
                }
                types.push(t);
            }
            let types = types.join(" | ");
            let mut short = esc(s(&e["short"]));
            if let Some(fields) = e.as_object() {
                for (name, value) in fields {
                    if name.starts_with("fixed") || name.starts_with("pattern") {
                        short.push_str(&format!(
                            "<br/>{name} <code>{}</code>",
                            esc(&value.to_string())
                        ));
                    }
                }
            }
            let b = &e["binding"];
            if let Some(url) = b["valueSet"].as_str() {
                let term = link(url, jobs);
                let strength = esc(s(&b["strength"]));
                bindings.push(row(&[&id, &strength, &term]));
                short.push_str(&format!("<br/>Binding: {term} ({strength})"));
            }
            for rule in rows(&e["constraint"]) {
                invariants.push(row(&[
                    &esc(s(&rule["key"])),
                    &id,
                    &esc(s(&rule["severity"])),
                    &esc(s(&rule["human"])),
                    &esc(s(&rule["expression"])),
                ]));
            }
            if scope == "snapshot" {
                for m in rows(&e["mapping"]) {
                    maps.push(row(&[&id, &esc(s(&m["identity"])), &esc(s(&m["map"]))]));
                }
            }
            let label = format!("<a href=\"{}-definitions.html#{id}\">{id}</a>", job.stem);
            elements.push(row(&[&label, &flags, &card, &types, &short]));
            let desc = esc(s(&e["definition"]));
            let note = esc(s(&e["comment"]));
            let prefix = match dict {
                "-key" => "key_",
                "-diff" => "diff_",
                _ => "",
            };
            definitions.push(row(&[
                &format!("<a name=\"{prefix}{id}\" href=\"#{prefix}{id}\"><b>{id}</b></a>"),
                &format!("{card} {flags} {types}<p>{desc}</p>{short}<p>{note}</p>"),
            ]));
        }
        let structure = table(
            &[
                "Name",
                "Flags",
                "Card.",
                "Type",
                "Description & Constraints",
            ],
            &elements,
        );
        add(scope, structure.clone());
        add(&format!("{scope}-all"), structure);
        add(
            &format!("dict{dict}"),
            table(&["Element", "Details"], &definitions),
        );
        let section = |label: &str, content: String| {
            if content.is_empty() {
                content
            } else {
                format!("<h4>{label}</h4>{content}")
            }
        };
        let title = if scope == "diff" {
            "Terminology Bindings (Differential)"
        } else {
            "Terminology Bindings"
        };
        add(
            &format!("tx{suffix}"),
            section(title, table(&["Path", "Strength", "Value set"], &bindings)),
        );
        add(
            &format!("inv{suffix}"),
            section(
                "Constraints",
                table(
                    &["Key", "Path", "Severity", "Description", "Expression"],
                    &invariants,
                ),
            ),
        );
    }
    let mut mappings = String::new();
    for (local, heading) in [
        (true, "Mappings to Structures in this Implementation Guide"),
        (false, "Mappings to other Structures"),
    ] {
        mappings.push_str(&format!("<h3>{heading}</h3>"));
        let mut found = false;
        for m in rows(&v["mapping"]) {
            let uri = s(&m["uri"]);
            if jobs.iter().any(|j| j.v["url"] == uri) == local {
                mappings.push_str(&format!(
                    "<p>{} ({}) – {}</p>",
                    esc(s(&m["name"])),
                    esc(s(&m["identity"])),
                    link(uri, jobs)
                ));
                found = true;
            }
        }
        if !found {
            mappings.push_str("<p>None declared.</p>");
        }
    }
    mappings.push_str("<h3>Other Mappings</h3>");
    mappings.push_str(&table(&["Element", "Identity", "Mapping"], &maps));
    add("maps", mappings);
    let summary = format!(
        "<p><b>Summary</b></p><p>Mandatory: {} elements. Must Support: {} elements.</p>",
        rows(snapshot)
            .filter(|e| e["min"].as_u64().unwrap_or_default() > 0 && diff.contains(s(&e["id"])))
            .count(),
        rows(snapshot).filter(|e| e["mustSupport"] == true).count()
    );
    add("summary", summary.clone());
    add("summary-all", summary);
    add(
        "sd-use-context",
        rows(&v["context"])
            .map(|c| format!("<p>Context: {}</p>", esc(s(&c["expression"]))))
            .collect(),
    );
    for f in FORMATS {
        add(&format!("pseudo-{f}"), String::new());
    }
}
pub(super) fn generate(job: &Job, jobs: &[Job], raw: &Parts) -> Parts {
    let mut parts = Parts::new();
    let v = job.v;
    let stem = &job.stem;
    let mut add = |name: &str, html: String| {
        parts.insert(format!("{stem}-{name}-en.xhtml"), html);
    };
    for fmt in FORMATS {
        let body = &raw[&format!("{stem}.{fmt}")];
        add(
            &format!("{fmt}-html"),
            format!("<pre><code class=\"language-{fmt}\">{body}</code></pre>"),
        );
    }
    let html = v
        .pointer("/text/div")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("<pre>{}</pre>", raw[&format!("{stem}.json")]));
    let mut view = html.clone();
    if job.example {
        let heading = format!(
            "<h2>{} {}</h2>",
            esc(s(&v["resourceType"])),
            esc(s(&v["id"]))
        );
        if view.starts_with(&format!(
            r#"<div xmlns="http://www.w3.org/1999/xhtml">{heading}"#
        )) {
            view = view.replacen(&heading, "", 1);
        }
    }
    if job.example
        || v["resourceType"] == "CapabilityStatement"
        || v["resourceType"] == "ImplementationGuide"
    {
        let mut targets = BTreeSet::new();
        collect_targets(v, &mut targets);
        let mut links = String::new();
        for other in jobs {
            if other.stem == job.stem {
                continue;
            }
            let id = format!("{}/{}", s(&other.v["resourceType"]), s(&other.v["id"]));
            if targets.contains(id.as_str())
                || other.v["url"].as_str().is_some_and(|u| targets.contains(u))
            {
                links.push_str(&format!(
                    "<li><a href=\"{}.html\">{}</a></li>",
                    other.stem,
                    esc(other.v["title"].as_str().unwrap_or(&id))
                ));
            }
        }
        if !links.is_empty() {
            view.push_str(&format!("<p>References</p><ul>{links}</ul>"));
        }
    }
    add("html", view);
    add(
        "history",
        format!(
            "<p>Version {} {}</p>",
            esc(s(&v["version"])),
            esc(s(&v["date"]))
        ),
    );
    add(
        "contained-index",
        rows(&v["contained"])
            .map(|r| format!("<p>{}/{}</p>", esc(s(&r["resourceType"])), esc(s(&r["id"]))))
            .collect(),
    );
    if v["resourceType"] == "Questionnaire" {
        fn items(v: &Value, fields: &mut Vec<String>) {
            for i in rows(&v["item"]) {
                fields.push(row(&[
                    &esc(s(&i["linkId"])),
                    &esc(s(&i["text"])),
                    &esc(s(&i["type"])),
                    if i["required"] == true { "Yes" } else { "No" },
                ]));
                items(i, fields);
            }
        }
        let mut fields = Vec::new();
        items(v, &mut fields);
        add(
            "tree",
            table(&["Link ID", "Question", "Type", "Required"], &fields),
        );
        add("form", html.clone());
        add(
            "logic",
            fields
                .iter()
                .enumerate()
                .filter_map(|(i, _)| v["item"][i].get("enableWhen"))
                .map(|r| format!("<pre>{}</pre>", esc(&r.to_string())))
                .collect(),
        );
        let responses = jobs
            .iter()
            .filter(|j| {
                j.v["resourceType"] == "QuestionnaireResponse"
                    && s(&j.v["questionnaire"]).ends_with(s(&v["id"]))
            })
            .map(|j| format!("<p><a href=\"{}.html\">{}</a></p>", j.stem, j.stem))
            .collect::<String>();
        add("responses", responses);
        add("links", String::new());
    }
    if v["resourceType"] == "CodeSystem" {
        add("content", html.clone());
    }
    if v["resourceType"] == "ValueSet" {
        let mut cld = "<h3>Logical Definition (CLD)</h3>".to_owned();
        for action in ["include", "exclude"] {
            for group in rows(&v["compose"][action]) {
                cld.push_str(&format!(
                    "<p><b>{action}</b> {} {}</p>",
                    link(s(&group["system"]), jobs),
                    esc(s(&group["version"]))
                ));
                for other in rows(&group["valueSet"]) {
                    cld.push_str(&format!("<p>{}</p>", link(s(other), jobs)));
                }
                for filter in rows(&group["filter"]) {
                    cld.push_str(&format!(
                        "<p>Where {} {} {}</p>",
                        esc(s(&filter["property"])),
                        esc(s(&filter["op"])),
                        esc(s(&filter["value"]))
                    ));
                }
                let codes = rows(&group["concept"])
                    .map(|c| row(&[&esc(s(&c["code"])), &esc(s(&c["display"]))]))
                    .collect::<Vec<_>>();
                cld.push_str(&table(&["Code", "Display"], &codes));
            }
        }
        if v["compose"].is_null() {
            cld.push_str("<p>No composition supplied.</p>");
        }
        add("cld", cld);
        let list = rows(&v["expansion"]["contains"])
            .map(|c| {
                row(&[
                    &esc(s(&c["system"])),
                    &esc(s(&c["code"])),
                    &esc(s(&c["display"])),
                ])
            })
            .collect::<Vec<_>>();
        add(
            "expansion",
            if list.is_empty() {
                "<p>No expansion supplied in the offline source.</p>".into()
            } else {
                table(&["System", "Code", "Display"], &list)
            },
        );
    }
    if let Some(url) = v["url"].as_str() {
        let links = jobs
            .iter()
            .filter(|j| {
                j.stem != *stem
                    && [
                        &j.v["baseDefinition"],
                        &j.v["meta"]["profile"],
                        &j.v["differential"],
                        &j.v["compose"],
                        &j.v["rest"],
                    ]
                    .iter()
                    .any(|x| references(x, url))
            })
            .map(|j| {
                format!(
                    "<li><a href=\"{}.html\">{}</a></li>",
                    j.stem,
                    esc(j.v["title"].as_str().unwrap_or(&j.stem))
                )
            })
            .collect::<String>();
        let xref = if links.is_empty() {
            links
        } else {
            format!("<p>Referenced by</p><ul>{links}</ul>")
        };
        add("xref", xref.clone());
        add("sd-xref", xref);
    }
    if v["resourceType"] == "StructureDefinition" {
        profile(job, jobs, &mut parts);
    }
    parts
}
fn references(v: &Value, url: &str) -> bool {
    match v {
        Value::Array(a) => a.iter().any(|x| references(x, url)),
        Value::Object(m) => m.values().any(|x| references(x, url)),
        Value::String(x) => x.split('|').next() == Some(url),
        _ => false,
    }
}

fn collect_targets<'a>(v: &'a Value, out: &mut BTreeSet<&'a str>) {
    match v {
        Value::Array(a) => {
            for child in a {
                collect_targets(child, out);
            }
        }
        Value::Object(o) => {
            for (k, child) in o {
                if matches!(
                    k.as_str(),
                    "url"
                        | "reference"
                        | "profile"
                        | "supportedProfile"
                        | "definition"
                        | "questionnaire"
                        | "valueSet"
                ) {
                    for item in std::iter::once(child).chain(rows(child)) {
                        if let Some(u) = item.as_str() {
                            out.insert(u.split('|').next().unwrap());
                        }
                    }
                }
                if k != "text" && k != "snapshot" {
                    collect_targets(child, out);
                }
            }
        }
        _ => (),
    }
}
