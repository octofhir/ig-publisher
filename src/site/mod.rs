//! Pinned R4 site generation. Read declarative templates, never their Ant scripts.
use crate::project::{Declaration, Project, read_json};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use maki_site::Templates;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
mod data;
mod downloads;
pub(crate) use downloads::{openapi, schematron};
mod expansion;
mod files;
mod formats;
mod fragments;
mod inspection;
mod links;
mod profile;
mod types;
mod xref;
pub(crate) use files::{archive_site, publish, remove_previous};
type Parts = BTreeMap<String, String>;
const BASE: &str = "fhir2.base.template#1.1.1";
const CHAIN: [&str; 3] = [BASE, "hl7.base.template#2.2.0", "hl7.fhir.template#2.2.0"];
const FORMATS: [&str; 3] = ["xml", "json", "ttl"];
fn safe(name: &str) -> bool {
    !name.starts_with('.')
        && !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn esc(s: &str) -> String {
    html_escape::encode_double_quoted_attribute(s).into_owned()
}
fn rows(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
// R4 packages can encode publisher-specific flags as ig-parameter extensions.
pub(crate) fn parameters(ig: &Value) -> impl Iterator<Item = (&str, &str)> {
    let definition = &ig["definition"];
    let extra = rows(&definition["extension"])
        .filter(|e| e["url"] == "http://hl7.org/fhir/tools/StructureDefinition/ig-parameter")
        .filter_map(|e| {
            let get = |key: &str| {
                rows(&e["extension"])
                    .find(|x| x["url"] == key)
                    .and_then(|x| x["valueString"].as_str())
            };
            Some((get("code")?, get("value")?))
        });
    extra.chain(rows(&definition["parameter"]).map(|v| (s(&v["code"]), s(&v["value"]))))
}
fn clean(src: &str) -> String {
    let t = src.replace("\r\n", "\n");
    t.strip_prefix("---\n---\n").unwrap_or(&t).into()
}
fn load(
    root: &Path,
    cache: &Path,
    out: &Path,
    template: &str,
    data: &Value,
) -> Result<(Templates, Parts)> {
    let mut includes = Parts::new();
    let mut layouts = Parts::new();
    let mut templates = Templates::default();
    let mut base = None;
    let mut chain = CHAIN
        .into_iter()
        .map(|id| (cache.join(id), Some(id)))
        .collect::<Vec<_>>();
    if let Some(local) = template.strip_prefix('#') {
        ensure!(safe(local), "invalid local template directory");
        let dir = root.join(local);
        ensure!(
            dir.canonicalize()?.starts_with(root)
                && dir
                    .join("package/package.json")
                    .canonicalize()?
                    .starts_with(root),
            "local template outside project"
        );
        chain.push((dir, None));
    }
    for (dir, id) in chain {
        let meta = read_json(&dir.join("package/package.json"))
            .with_context(|| format!("reading template {}", dir.display()))?;
        ensure!(meta["type"] == "fhir.template", "invalid template metadata");
        if let Some((parent, version)) = base {
            let pinned = &meta["dependencies"][parent];
            ensure!(
                meta["base"] == parent
                    && (pinned == version || id.is_none() && pinned == "current"),
                "unexpected template parent in {}",
                dir.display()
            );
        }
        if let Some(id) = id {
            let (name, version) = id.split_once('#').unwrap();
            ensure!(
                meta["name"] == name && meta["version"] == version,
                "invalid template {id}"
            );
            base = Some((name, version));
        }
        for folder in ["includes", "layouts", "content"] {
            let src = dir.join(folder);
            for path in files::tree(&src)? {
                let name = path.to_str().context("template path")?.replace('\\', "/");
                if path
                    .components()
                    .any(|c| c.as_os_str().to_string_lossy().starts_with("."))
                {
                    continue;
                }
                let file = src.join(&path);
                if folder == "content" {
                    if matches!(
                        name.as_str(),
                        "searchform.html" | "assets/js/artifacts-table-data.js"
                    ) {
                        templates.add(&name, &clean(&fs::read_to_string(file)?))?;
                    } else {
                        files::dual(out, &path, &fs::read(file)?)?;
                    }
                } else {
                    let target = if folder == "includes" {
                        &mut includes
                    } else {
                        &mut layouts
                    };
                    let text = clean(&fs::read_to_string(file)?);
                    if let Some(key) = name.strip_prefix("_append.") {
                        target.entry(key.into()).or_default().push_str(&text)
                    } else {
                        target.insert(name, text);
                    }
                }
            }
        }
    }
    for (name, text) in includes {
        if name == "artifacts.xml" {
            templates.add("en/artifacts.xml", &text)?;
        }
        templates.add(&name, &text)?;
    }
    let pubpack = cache.join("hl7.fhir.pubpack#0.2.14/package/other");
    for path in files::tree(&pubpack)? {
        if matches!(
            path.extension().and_then(|n| n.to_str()),
            Some("css" | "js" | "gif" | "png" | "svg" | "jpg" | "woff" | "ttf" | "eot" | "ico")
        ) {
            files::dual(out, &path, &fs::read(pubpack.join(&path))?)?;
        }
    }
    for folder in [
        "input/images",
        "input/pagecontent",
        "input/intro-notes",
        "fsh-generated/includes",
        "input/includes",
    ] {
        let src = root.join(folder);
        ensure!(
            !src.exists() || src.canonicalize()?.starts_with(root),
            "outside project {folder}"
        );
        for path in files::tree(&src)? {
            let name = path.to_str().context("input path")?.replace('\\', "/");
            if path
                .components()
                .any(|c| c.as_os_str().to_string_lossy().starts_with("."))
            {
                continue;
            }
            let file = src.join(&path);
            if folder == "input/images" {
                if !name.starts_with('.') {
                    files::dual(out, &path, &fs::read(file)?)?;
                }
                continue;
            }
            if !matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("html" | "md" | "xml" | "xhtml" | "txt" | "svg")
            ) {
                continue;
            }
            let mut source = clean(&fs::read_to_string(file)?);
            if name == "menu.xml" {
                source = data::menu(source, data);
            }
            templates.add(&name, &source)?;
            templates.add(&format!("en/{name}"), &source)?;
        }
    }
    if !["input/includes", "fsh-generated/includes"]
        .iter()
        .any(|dir| root.join(dir).join("menu.xml").exists())
    {
        templates.add("en/menu.xml",r#"<ul class="nav navbar-nav"><li><a href="index.html">Home</a></li><li><a href="artifacts.html">Artifacts</a></li></ul>"#)?;
    }
    Ok((templates, layouts))
}
fn substitute(src: &str, v: &Value, fmt: &str) -> String {
    src.replace("{{[name]}}", &format!("{}-{fmt}-html", s(&v["id"])))
        .replace("{{[type]}}", s(&v["resourceType"]))
        .replace("{{[id]}}", s(&v["id"]))
        .replace("{{[lang]}}", "en")
        .replace("{{[langsuffix]}}", "-en")
        .replace("{{[fmt]}}", fmt)
}
struct Page {
    file: String,
    layout: String,
    fmt: String,
}
fn pages(v: &Value, defaults: &Value, example: bool) -> Result<Vec<Page>> {
    let kind = s(&v["resourceType"]);
    let key = match kind {
        "ImplementationGuide" => "ImplementationGuide:base",
        "StructureDefinition" if v["type"] == "Extension" => "StructureDefinition:extension",
        _ if example && defaults[kind].is_null() => "example",
        _ => kind,
    };
    let field = |k: &str| {
        defaults[key]
            .get(k)
            .unwrap_or(&defaults["Any"][k])
            .as_str()
            .unwrap_or_default()
    };
    let mut pages = Vec::new();
    for name in [
        "base",
        "defns",
        "mappings",
        "testing",
        "examples",
        "format",
        "change-history",
        "profile-history",
    ] {
        let layout = field(&format!("template-{name}"));
        if layout.is_empty() {
            continue;
        }
        let layout = layout
            .strip_prefix("template/layouts/")
            .context("unsupported template layout")?;
        for fmt in if name == "format" {
            &FORMATS[..]
        } else {
            &[""][..]
        } {
            let file = substitute(field(name), v, fmt);
            ensure!(
                safe(&file) && file.ends_with(".html"),
                "invalid layout destination {file}"
            );
            pages.push(Page {
                file,
                layout: layout.into(),
                fmt: fmt.to_string(),
            });
        }
    }
    Ok(pages)
}
fn output(
    t: &Templates,
    template: &str,
    name: &str,
    site: &Value,
    parts: &Parts,
) -> Result<String> {
    let page = json!({"name":name,"path":format!("en/{name}")});
    let ig = &site["data"]["fhir"]["ig"];
    let banner = format!(
        "{} - Local development build (v{}) generated by igpub and Maki.",
        esc(s(&ig["title"])),
        esc(s(&ig["version"]))
    );
    let html = t
        .render(template, site, &page, parts)
        .with_context(|| format!("rendering {name}"))?;
    Ok(html.replace("Publish Box goes here", &banner))
}

pub(super) fn render(
    p: &mut Project,
    root: &Path,
    cache: &Path,
    out: &Path,
    now: DateTime<Utc>,
    generated: &BTreeSet<String>,
) -> Result<()> {
    ensure!(
        matches!(
            p.report.template.as_str(),
            "hl7.fhir.template#2.2.0" | "hl7.fhir.template#current"
        ) || p.report.template.starts_with('#'),
        "site requires hl7.fhir.template#2.2.0"
    );
    fs::create_dir_all(out.join("en"))?;
    let config = read_json(&cache.join(BASE).join("config.json"))?;
    let (names, expanded) = inspection::prepare(p, root, cache, now)?;
    let guide = crate::package::packaged_guide(p)?;
    let mut records = vec![(&guide, false)];
    for (key, r) in &p.resources {
        records.push((
            &r.data,
            matches!(p.declared.get(key), Some(Declaration::Example(_)))
                || r.file.contains("/examples/"),
        ));
    }
    let dependencies = Dependencies::new(&p.guide, cache);
    let mut jobs = Vec::new();
    for (v, example) in &records {
        let stem = format!("{}-{}", s(&v["resourceType"]), s(&v["id"]));
        ensure!(
            safe(&stem) && safe(s(&v["id"])),
            "invalid resource basename"
        );
        jobs.push(Job {
            dependencies: &dependencies,
            stem,
            v,
            example: *example,
            pages: pages(v, &config["defaults"], *example)?,
        });
    }
    let (site, mut parts, chapters) = data::context(p, &jobs, root, cache, now)?;
    let (mut templates, layouts) = load(root, cache, out, &p.report.template, &site["data"])?;
    fragments::guide(&jobs, &mut parts, &p.guide);
    let mut model = formats::Model::new(cache);
    expansion::write(
        out,
        &mut model,
        &jobs,
        &expanded,
        now,
        s(&site["data"]["fhir"]["canonical"]),
    )?;
    let mut all = Vec::new();
    let mut examples = Vec::new();
    let suppress = rows(&p.guide["definition"]["parameter"])
        .filter(|v| v["code"] == "suppressed-ids")
        .map(|v| s(&v["value"]))
        .collect::<BTreeSet<_>>();
    files::dual(
        out,
        Path::new("fhir-publisher-scripts.js"),
        include_bytes!("site.js"),
    )?;
    downloads::generate(out, &jobs)?;
    downloads::compare_versions(out, cache, &jobs, &p.guide)?;

    for job in &jobs {
        if !job.example || job.v["resourceType"] == "Questionnaire" {
            all.push(job.stem.clone());
        }
        if job.example {
            examples.push(job.stem.clone());
        }
        let mut public = job.v.clone();
        if public["language"].is_null() {
            public["language"] = json!("en");
        }
        let key = format!("{}/{}", s(&public["resourceType"]), s(&public["id"]));
        if suppress.contains(key.as_str()) {
            public.as_object_mut().unwrap().remove("id");
        }
        for fmt in FORMATS {
            let body = model.serialize(&public, fmt, s(&site["data"]["fhir"]["canonical"]))?;
            let name = format!("{}.{fmt}", job.stem);
            files::dual(out, Path::new(&name), body.as_bytes())?;
            parts.insert(name, esc(&body));
        }
    }
    for fmt in FORMATS {
        files::bundle(out, "definitions", fmt, &all)?;
        files::bundle(out, "examples", fmt, &examples)?;
    }
    for name in ["assets/js/artifacts-table-data.js", "searchform.html"] {
        let mut result = output(&templates, name, name, &site, &parts)?;
        if name == "searchform.html" {
            let canonical = s(&site["data"]["fhir"]["canonical"]);
            if canonical.starts_with("http://") || canonical.starts_with("https://") {
                result = result.replace(
                    "href=\"history.html\"",
                    &format!("href=\"{}/history.html\"", esc(canonical)),
                );
            }
        }
        files::dual(out, Path::new(name), result.as_bytes())?;
    }
    for (file, md) in chapters {
        let wrapper = if md {
            "{% include template-page-md.html lang='en' %}"
        } else {
            "{% include template-page.html lang='en' %}"
        };
        templates.add("chapter", wrapper)?;
        files::page(
            out,
            &file,
            output(&templates, "chapter", &file, &site, &parts)?,
        )?;
    }
    let terminology = crate::narrative::Links::index(p, cache);
    let usages = xref::Usages::new(&jobs);
    for job in &jobs {
        let mut additions = fragments::generate(
            job,
            &jobs,
            &parts,
            expanded.get(s(&job.v["url"])),
            &usages,
            &terminology,
            cache,
        );
        // Keep generated narrative prose out of the authored conformance
        // check. The wrapper is site-only and never enters Resource.text.
        if job.v["resourceType"] == "CapabilityStatement"
            && generated.contains(&format!("CapabilityStatement/{}", s(&job.v["id"])))
            && let Some(body) = additions.get_mut(&format!("{}-html-en.xhtml", job.stem))
        {
            *body = format!(r#"<section data-fhir="generated">{body}</section>"#);
        }
        let keys = additions.keys().cloned().collect::<Vec<_>>();
        parts.extend(additions);
        for page in &job.pages {
            let layout = layouts
                .get(&page.layout)
                .with_context(|| format!("missing layout {}", page.layout))?;
            templates.add("layout", &substitute(layout, job.v, &page.fmt))?;
            files::page(
                out,
                &page.file,
                output(&templates, "layout", &page.file, &site, &parts)?,
            )?;
        }
        for key in keys {
            parts.remove(&key);
        }
    }
    links::audit(out, p, root, &names)
}
struct Dependencies {
    inherited: bool,
    sites: Vec<(String, String, PathBuf)>,
}
impl Dependencies {
    fn new(ig: &Value, cache: &Path) -> Self {
        let sites = rows(&ig["dependsOn"])
            .filter_map(|dep| {
                let name = s(&dep["packageId"]);
                let version = s(&dep["version"]);
                if !crate::package::token(name) || !crate::package::token(version) {
                    return None;
                }
                let dir = cache.join(format!("{name}#{version}/package"));
                let meta = read_json(&dir.join("package.json")).ok()?;
                let url = meta["url"].as_str()?.trim_end_matches('/');
                let base = meta["canonical"].as_str()?.trim_end_matches('/');
                (meta["name"] == name
                    && meta["version"] == version
                    && (url.starts_with("https://") || url.starts_with("http://")))
                .then(|| (format!("{base}/"), url.to_owned(), dir))
            })
            .collect();
        Self {
            inherited: !parameters(ig)
                .any(|(k, v)| k == "show-inherited-invariants" && v == "false"),
            sites,
        }
    }
}
fn dependency(jobs: &[Job], key: &str) -> Option<(String, PathBuf)> {
    jobs.first()?
        .dependencies
        .sites
        .iter()
        .find_map(|(prefix, web, dir)| {
            let (kind, id) = key.strip_prefix(prefix)?.split_once('/')?;
            if !matches!(kind, "StructureDefinition" | "ValueSet" | "CodeSystem") || !safe(id) {
                return None;
            }
            let file = dir.join(format!("{kind}-{id}.json"));
            file.is_file()
                .then(|| (format!("{web}/{kind}-{id}.html"), file))
        })
}

struct Job<'a> {
    dependencies: &'a Dependencies,
    stem: String,
    v: &'a Value,
    example: bool,
    pages: Vec<Page>,
}

/// Use the same differential hierarchy for package XHTML and site views.
pub(crate) fn profile_narratives(p: &mut Project, cache: &Path, generated: &BTreeSet<String>) {
    let dependencies = Dependencies::new(&p.guide, cache);
    let jobs = p
        .resources
        .values()
        .filter_map(|r| {
            let v = &r.data;
            let stem = format!("{}-{}", s(&v["resourceType"]), s(&v["id"]));
            safe(&stem).then_some(Job {
                dependencies: &dependencies,
                stem,
                v,
                example: false,
                pages: Vec::new(),
            })
        })
        .collect::<Vec<_>>();
    let mut result = Vec::new();
    for key in generated {
        let v = &p.resources[key].data;
        if v["resourceType"] != "StructureDefinition" || !v["snapshot"]["element"].is_array() {
            continue;
        }
        let Some(job) = jobs.iter().find(|j| std::ptr::eq(j.v, v)) else {
            continue;
        };
        let mut parts = Parts::new();
        fragments::profile(job, &jobs, &mut parts, cache, true);
        if let Some(table) = parts
            .get(&format!("{}-diff-en.xhtml", job.stem))
            .filter(|x| !x.is_empty())
        {
            let mut table = table.replace(" data-fhir=\"generated\"", "");
            if v["abstract"] == true
                && let Some(canonical) = v["url"].as_str()
            {
                let children = jobs
                    .iter()
                    .filter(|other| {
                        s(&other.v["baseDefinition"]).split('|').next() == Some(canonical)
                    })
                    .map(|other| fragments::link(s(&other.v["url"]), &jobs))
                    .collect::<Vec<_>>();
                if !children.is_empty() {
                    table.push_str(&format!("<p>Derived profiles: {}</p>", children.join(", ")));
                }
            }
            result.push((
                key,
                format!(
                    r#"<div xmlns="http://www.w3.org/1999/xhtml"><h2>{}</h2>{table}</div>"#,
                    esc(v["title"].as_str().unwrap_or(&job.stem))
                ),
            ));
        }
    }
    for (key, html) in result {
        p.resources.get_mut(key).unwrap().data["text"]["div"] = Value::String(html);
    }
}
