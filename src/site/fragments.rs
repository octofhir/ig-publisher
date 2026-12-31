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
pub(super) fn link(url: &str, jobs: &[Job]) -> String {
    let key = url.split('|').next().unwrap_or_default();
    if let Some(j) = jobs.iter().find(|j| j.v["url"] == key) {
        return format!(
            "<a href=\"{}.html\">{}</a>",
            j.stem,
            esc(j.v["title"].as_str().unwrap_or(key))
        );
    }
    if let Some((href, _)) = dependency(jobs, key) {
        return format!(r#"<a href="{}">{}</a>"#, esc(&href), esc(url));
    }
    if let Some(href) = crate::narrative::external(key) {
        return format!("<a href=\"{}\">{}</a>", esc(&href), esc(url));
    }
    if key.starts_with("https://") || key.starts_with("http://") {
        return format!("<a href=\"{}\">{}</a>", esc(key), esc(url));
    }
    esc(url)
}
fn binding_rows(out: &mut Vec<String>, path: &str, b: &Value, jobs: &[Job]) {
    if !b.is_object() {
        return;
    }
    let url = s(&b["valueSet"]);
    let strength = esc(s(&b["strength"]));
    let mut add = |id: &str, status: &str, usage: &str, code: &str, desc: &str| {
        let (base, version) = code.split_once('|').unwrap_or((code, ""));
        let source = if code.is_empty() {
            ""
        } else if jobs.iter().any(|j| j.v["url"] == base) {
            "This guide"
        } else if base.starts_with("http://hl7.org/fhir/ValueSet/") {
            "FHIR"
        } else {
            "External"
        };
        let term = if code.is_empty() {
            String::new()
        } else {
            format!(
                r#"<span data-clipboard-text="{}">{}</span>"#,
                esc(code),
                link(code, jobs)
            )
        };
        out.push(row(&[
            id,
            status,
            usage,
            &term,
            &esc(version),
            source,
            desc,
        ]));
    };
    add(
        path,
        "Base",
        &strength,
        url,
        &profile::binding_description(b),
    );
    for ext in rows(&b["extension"]) {
        let kind = match s(&ext["url"]).rsplit('/').next() {
            Some("elementdefinition-maxValueSet") => "Max Binding",
            Some("elementdefinition-minValueSet") => "Min Binding",
            _ => continue,
        };
        if let Some(url) = ext["valueCanonical"]
            .as_str()
            .or_else(|| ext["valueUri"].as_str())
        {
            add("", "Additional / all", kind, url, "");
        }
    }
}

pub(super) fn profile(job: &Job, jobs: &[Job], parts: &mut Parts, cache: &Path, narrative: bool) {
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
        if narrative && scope != "diff" {
            continue;
        }
        let mut elements = Vec::new();
        let mut bindings = Vec::new();
        let mut constraints = BTreeMap::<String, (&Value, Vec<String>)>::new();
        let mut definitions = Vec::new();
        let view = profile::view(v, scope);
        let prefix = match dict {
            "-key" => "key_",
            "-diff" => "diff_",
            _ => "",
        };
        let hierarchy = match dict {
            "-key" => "k-",
            "-diff" => "",
            _ => "s-",
        };
        let mut anchors = view
            .elements
            .iter()
            .map(|(e, _, _)| s(&e["id"]).to_owned())
            .collect::<BTreeSet<_>>();
        let mut hierarchy_ids = BTreeMap::<String, usize>::new();
        for (e, display, change) in &view.elements {
            let key = s(&e["id"]);
            let ms = e["mustSupport"] == true;
            let id = esc(display);
            let differential = scope == "diff";
            let rules = if differential {
                change.unwrap_or(&Value::Null)
            } else {
                e
            };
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
            let mut short = esc(s(&e["short"]));
            let types = if differential
                && v["type"] != "Extension"
                && e["max"] == "0"
                && key.ends_with("[x]")
                && !rules["type"].is_array()
            {
                rows(&e["type"])
                    .map(|ty| types::one(ty, jobs, false))
                    .collect::<Vec<_>>()
                    .join(", ")
            } else if differential
                && rules["type"].is_null()
                && e["type"][0]["code"] == "Extension"
                && let Some(url) = e["type"][0]["profile"][0].as_str()
                && let Some((href, _)) = dependency(jobs, url.split('|').next().unwrap())
            {
                format!(r#"<a href="{}">{}</a>"#, esc(&href), esc(url))
            } else {
                types::display(v, e, jobs, &mut short, cache)
            };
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
            if !differential || rules["slicing"].is_object() {
                short.push_str(&profile::slicing(rules));
            }
            let b = &e["binding"];
            binding_rows(&mut bindings, &id, &rules["binding"], jobs);
            if let Some(url) = b["valueSet"].as_str() {
                let term = link(url, jobs);
                let strength = esc(s(&b["strength"]));
                short.push_str(&format!(
                    "<br/>Binding: {term} ({strength}){}",
                    if differential && !rules["binding"].is_object() {
                        String::new()
                    } else {
                        profile::binding_description(b)
                    }
                ));
            }
            for ext in rows(&rules["binding"]["extension"]) {
                let label = match s(&ext["url"]).rsplit('/').next() {
                    Some("elementdefinition-minValueSet") => "Minimum",
                    Some("elementdefinition-maxValueSet") => "Maximum",
                    _ => continue,
                };
                if let Some(value) = ext["valueCanonical"]
                    .as_str()
                    .or_else(|| ext["valueUri"].as_str())
                {
                    short.push_str(&format!("<br/>{label} binding: {}", link(value, jobs)));
                }
            }
            for rule in rows(&rules["constraint"]) {
                if !differential
                    && !job.dependencies.inherited
                    && !rows(&v["differential"]["element"])
                        .any(|elem| rows(&elem["constraint"]).any(|c| c["key"] == rule["key"]))
                {
                    continue;
                }
                constraints
                    .entry(esc(s(&rule["key"])))
                    .or_insert_with(|| (rule, Vec::new()))
                    .1
                    .push(id.clone());
            }
            if scope == "snapshot" {
                for m in rows(&e["mapping"]) {
                    maps.push(row(&[&id, &esc(s(&m["identity"])), &esc(s(&m["map"]))]));
                }
            }
            let actual = esc(key);
            let target = if narrative {
                id.clone()
            } else if !display.ends_with("[x]")
                && scope != "snapshot"
                && view.implicit.contains(display)
            {
                actual.clone()
            } else {
                format!("{prefix}{actual}")
            };
            let label = format!(
                "<a href=\"{}-definitions.html#{target}\">{id}</a>",
                job.stem
            );
            let all_slices = e["slicing"].is_object()
                && (!differential || rules["slicing"].is_object())
                && !s(&e["path"]).ends_with(".extension")
                && !key.contains("[x]")
                && !s(&e["path"]).ends_with(".modifierExtension")
                && view
                    .elements
                    .iter()
                    .any(|(_, x, _)| x.starts_with(&format!("{display}.")));
            if !(!differential && e["max"] == "0" && key.ends_with("[x]")) {
                let mut anchor = |value: &str| {
                    let fragment = format!("{hierarchy}{}", esc(value).replace("[x]", "_x_"));
                    let count = hierarchy_ids.entry(fragment.clone()).or_default();
                    *count += 1;
                    let frag = if *count == 1 {
                        fragment
                    } else {
                        format!("{fragment}.{count}")
                    };
                    format!(r#"<a name="{frag}"></a>"#)
                };
                let name = format!("{}{label}", anchor(display));
                if !display.ends_with("[x]")
                    && scope != "snapshot"
                    && view.implicit.contains(display)
                    && change.is_none()
                {
                    elements.push(row(&[
                        &format!("{name} (slices)"),
                        "",
                        "",
                        "",
                        "Content/Rules for all slices",
                    ]));
                    continue;
                }
                let alternatives = rows(&e["type"]).count() > 1
                    && display.ends_with("[x]")
                    && (!differential || rules["type"].is_array());
                elements.push(row(&[
                    &name,
                    &flags,
                    &card,
                    if alternatives { "" } else { &types },
                    &short,
                ]));
                if alternatives {
                    let base = display.trim_end_matches("[x]");
                    for ty in rows(&e["type"]) {
                        let mut code = s(&ty["code"]).to_string();
                        if let Some(first) = code.get_mut(..1) {
                            first.make_ascii_uppercase()
                        }
                        let choice = esc(&format!("{base}{code}"));
                        elements.push(row(&[
                            &format!("<span class=\"choice\">{choice}</span>"),
                            "",
                            "",
                            &types::one(ty, jobs, true),
                            "",
                        ]));
                    }
                }
                let inherited_slices = differential
                    && change.is_some()
                    && rules["slicing"].is_null()
                    && !display.ends_with("[x]")
                    && diff
                        .iter()
                        .any(|id| id.strip_prefix(display).is_some_and(|p| p.starts_with(':')));
                if all_slices || inherited_slices {
                    let title = format!("{}<b>{id} — All Slices</b>", anchor(display));
                    elements.push(row(&[&title, "", "", "", "Content/Rules for all slices"]));
                }
                if !differential
                    && e["slicing"].is_object()
                    && key.ends_with("[x]")
                    && key != s(&e["path"])
                {
                    let title = format!("{}<b>Slices for {id}</b>", anchor(s(&e["path"])));
                    elements.push(row(&[&title, "", "", "", "Content/Rules for all slices"]));
                }
            }
            if !display.ends_with("[x]")
                && scope != "snapshot"
                && view.implicit.contains(display)
                && change.is_none()
            {
                continue;
            }
            let desc = esc(s(&e["definition"]));
            let note = esc(s(&e["comment"]));
            let mut alias_links = String::new();
            for alias in profile::aliases(e) {
                if anchors.insert(alias.clone()) {
                    alias_links.push_str(&format!("<a name=\"{prefix}{}\"></a>", esc(&alias)));
                }
            }
            let details = profile::details(e);
            definitions.push(row(&[
                &format!("{alias_links}<a name=\"{prefix}{actual}\" href=\"#{prefix}{actual}\"><b>{id}</b></a>"),
                &format!("{card} {flags} {types}<p>{desc}</p>{short}<p>{note}</p>{details}"),
            ]));
        }
        // The binding index covers typed choice alternatives even where
        // the hierarchy only exposes the explicitly constrained slice.
        if scope != "diff" {
            let shown = view
                .elements
                .iter()
                .map(|(e, _, _)| s(&e["id"]))
                .collect::<BTreeSet<_>>();
            for e in rows(snapshot) {
                let id = s(&e["id"]);
                if id.contains("[x]:")
                    && !shown.contains(id)
                    && e["sliceName"].is_string()
                    && e["max"] != "0"
                {
                    binding_rows(&mut bindings, &esc(id), &e["binding"], jobs);
                }
            }
        }
        let invariants = constraints
            .into_iter()
            .map(|(key, (rule, paths))| {
                row(&[
                    &key,
                    &esc(profile::grade(rule)),
                    &paths.join(", "),
                    &esc(s(&rule["human"])),
                    &esc(s(&rule["expression"])),
                ])
            })
            .collect::<Vec<_>>();
        let structure = table(
            &[
                "Name",
                "Flags",
                "Card.",
                "Type",
                "Description &amp; Constraints",
            ],
            &elements,
        );
        if narrative {
            add(scope, structure);
            return;
        }
        add(scope, structure.clone());
        add(
            &format!("{scope}-all"),
            structure.replace("<a name=\"", "<a name=\"all-"),
        );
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
            section(
                title,
                table(
                    &[
                        "Path",
                        "Status",
                        "Usage",
                        "ValueSet",
                        "Version",
                        "Source",
                        "Documentation",
                    ],
                    &bindings,
                ),
            ),
        );
        add(
            &format!("inv{suffix}"),
            section(
                "Constraints",
                table(
                    &["Id", "Grade", "Path(s)", "Description", "Expression"],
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
        "<div data-fhir=\"generated\"><p><b>Summary</b></p>{}<p>Mandatory: {} elements. Must Support: {} elements.</p></div>",
        maki_site::markdown(s(&v["description"])),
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
pub(super) fn generate(
    job: &Job,
    jobs: &[Job],
    raw: &Parts,
    expansion: Option<&Value>,
    usages: &xref::Usages,
    terminology: &crate::narrative::Links,
    cache: &Path,
) -> Parts {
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
    if v["resourceType"] == "OperationDefinition" {
        for param in rows(&v["parameter"]) {
            if let Some(doc) = param["documentation"].as_str() {
                view.push_str(&format!(
                    "<p><b>{}</b></p>{}",
                    esc(s(&param["name"])),
                    maki_site::markdown(doc)
                ));
            }
        }
    }
    if v["resourceType"] == "OperationDefinition" {
        view = format!("<section data-fhir=\"generated\">{view}</section>");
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
                    .map(|c| {
                        row(&[
                            &terminology.code(s(&group["system"]), s(&c["code"])),
                            &esc(s(&c["display"])),
                        ])
                    })
                    .collect::<Vec<_>>();
                cld.push_str(&table(&["Code", "Display"], &codes));
            }
        }
        if v["compose"].is_null() {
            cld.push_str("<p>No composition supplied.</p>");
        }
        add("cld", cld);
        let list = rows(&expansion.unwrap_or(&v["expansion"])["contains"])
            .map(|c| {
                row(&[
                    &link(s(&c["system"]), jobs),
                    &terminology.code(s(&c["system"]), s(&c["code"])),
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
    if v["url"].is_string() {
        let xref = usages.render(v);
        add("xref", xref.clone());
        add("sd-xref", xref);
    }
    if v["resourceType"] == "StructureDefinition" {
        profile(job, jobs, &mut parts, cache, false);
    }
    parts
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
