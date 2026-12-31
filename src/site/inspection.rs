//! Additional diagnostics applicable only to rendered guides. Do not fetch URLs.
use super::*;
use crate::{Issue, Report};
use regex::Regex;
use std::sync::LazyLock;

fn finding(
    report: &mut Report,
    file: &str,
    severity: &'static str,
    code: &str,
    path: &str,
    message: String,
) {
    report.issues.push(Issue {
        file: file.into(),
        severity,
        code: code.into(),
        path: path.into(),
        message,
    });
}

pub(super) static LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)<a\b[^>]*?\shref\s*=\s*["']([^"'<>]+)["']"#).unwrap());
static SKIP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)<!--.*?-->|<script\b[^>]*>.*?</script>|<style\b[^>]*>.*?</style>|<pre\b[^>]*>.*?</pre>|<code\b[^>]*>.*?</code>").unwrap()
});
static KEYWORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(?:SHALL NOT|SHOULD NOT|SHALL|MAY|SHOULD)\b").unwrap());
static ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)<[a-z][^>]*?\s(id|name)\s*=\s*["']([^"'<>]+)["']"#).unwrap()
});
static TABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<(/?)(th|td|tr|table|body)\b[^>]*>").unwrap());

pub(super) struct Guide {
    prefix: String,
    urls: BTreeSet<String>,
}
impl Guide {
    pub(super) fn new(p: &Project) -> Self {
        let canonical = s(&p.guide["url"])
            .split("/ImplementationGuide/")
            .next()
            .unwrap_or_default();
        Self {
            prefix: format!("{canonical}/"),
            urls: p
                .resources
                .values()
                .filter_map(|r| r.data["url"].as_str().map(str::to_owned))
                .collect(),
        }
    }
    pub(super) fn page_path<'a>(&self, url: &'a str) -> Option<&'a str> {
        if self.prefix == "/" || self.urls.contains(url) {
            return None;
        }
        url.strip_prefix(&self.prefix)
    }
    pub(super) fn local(&self, url: &str) -> bool {
        self.prefix != "/"
            && url.starts_with(&self.prefix)
            && !matches!(
                &url[self.prefix.len()..],
                "" | "history.html" | "index.html" | "package-list.json"
            )
    }
    pub(super) fn page(&self, report: &mut Report, file: &str, html: &str, embedded: bool) {
        let cleaned = SKIP.replace_all(html, " ");
        if embedded && file.starts_with("en/") && !html.contains("id=\"publish-box\"") {
            finding(
                report,
                file,
                "error",
                "missing-publish-box",
                "",
                "The embedded HTML page has no publication status box.".into(),
            );
        }
        if embedded {
            // HTML parsers repair mismatched table tags. Inspect the original
            // source as well so the author can locate the offending cell.
            let mut stack = Vec::new();
            for cap in TABLE.captures_iter(&cleaned) {
                let tag = cap[2].to_ascii_lowercase();
                if cap[1].is_empty() {
                    stack.push(tag);
                    continue;
                }
                if let Some(open) = stack.last()
                    && *open != tag
                    && !(open == "td" && tag == "tr")
                {
                    let line = 1 + cleaned[..cap.get(0).unwrap().start()].matches('\n').count();
                    finding(
                        report,
                        file,
                        "warning",
                        "table-markup",
                        &format!("line {line}"),
                        format!("Closing {tag} while {open} is still open."),
                    );
                }
                if let Some(i) = stack.iter().rposition(|v| *v == tag) {
                    stack.truncate(i);
                }
            }
        }
        let mut seen = BTreeSet::new();
        let mut duplicate = BTreeMap::<String, BTreeSet<String>>::new();
        for c in ID.captures_iter(&cleaned) {
            let key = (&c[1], &c[2]);
            if key.0 == "name" && !c[0].starts_with("<a ") {
                continue;
            }
            if !seen.insert((c[1].to_owned(), c[2].to_owned())) {
                duplicate
                    .entry(c[1].into())
                    .or_default()
                    .insert(c[2].into());
            }
        }
        for (attribute, ids) in duplicate {
            let list = ids.into_iter().collect::<Vec<_>>().join(", ");
            finding(
                report,
                file,
                "warning",
                "duplicate-anchor",
                &list,
                format!("Repeated {attribute} attributes: {list}."),
            );
        }
        for cap in LINK.captures_iter(&cleaned) {
            let href = html_escape::decode_html_entities(&cap[1]);
            if self.urls.contains(href.as_ref()) {
                finding(report,file,"warning","canonical-link",&href,"An unversioned canonical link can open a different release. Use a relative page link.".into());
            } else if self.local(&href) && !self.page_path(&href).is_some_and(links::archived) {
                finding(
                    report,
                    file,
                    "error",
                    "canonical-target",
                    &href,
                    format!(
                        "Absolute guide link {href} cannot be resolved in the offline release map."
                    ),
                );
            }
        }
        if file.ends_with("-definitions.html")
            || file.ends_with("-mappings.html")
            || file.ends_with("-examples.html")
        {
            return;
        }
        static MARKUP: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?is)<span\b[^>]*conformance[^>]*>.*?</span>|<[^>]*>").unwrap()
        });
        static GENERATED: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"(?is)<div data-fhir="generated">.*?</div>|<section data-fhir="generated">.*?</section>|<table\b[^>]*data-fhir="generated"[^>]*>.*?</table>"#).unwrap()
        });
        let authored = GENERATED.replace_all(&cleaned, " ");
        let plain = MARKUP.replace_all(&authored, " ");
        if let Some(word) = KEYWORD.find(&plain) {
            finding(
                report,
                file,
                "information",
                "unmarked-conformance",
                word.as_str(),
                format!(
                    "{} occurs outside a marked conformance clause.",
                    word.as_str()
                ),
            );
        }
    }
}

pub(super) fn prepare(
    p: &mut Project,
    root: &Path,
    cache: &Path,
    now: DateTime<Utc>,
) -> Result<(Parts, BTreeMap<String, Value>)> {
    if parameters(&p.guide).any(|(code, value)| code == "auto-oid-root" && !value.is_empty()) {
        finding(
            &mut p.report,
            "n/a",
            "information",
            "offline-oid-root",
            "ImplementationGuide",
            "Cannot verify auto-oid-root against the OID registry offline.".into(),
        );
    }
    let mut versions = BTreeMap::new();
    for (code, value) in parameters(&p.guide) {
        if code == "path-pages"
            && matches!(
                value,
                "input/pagecontent" | "input/intro-notes" | "fsh-generated/includes"
            )
        {
            let dir = root.join(value);
            for f in files::tree(&dir)? {
                if f.extension().and_then(|x| x.to_str()) != Some("md") {
                    continue;
                }
                let bytes = fs::read(dir.join(&f))?;
                if bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<') {
                    for prefix in ["", "en/"] {
                        if prefix == "en/" && value == "input/pagecontent" {
                            continue;
                        }
                        finding(&mut p.report,&format!("{prefix}{}",f.to_string_lossy()),"warning","html-in-markdown",value,"A declared page input starts with HTML. Serving the raw Markdown may allow HTML interpretation.".into());
                    }
                }
            }
        }
        if code == "path-expansion-params" {
            let candidate = root.join("fsh-generated/resources").join(value);
            if candidate.is_file() && candidate.canonicalize()?.starts_with(root) {
                let params = read_json(&candidate)?;
                for item in rows(&params["parameter"]) {
                    if item["name"] == "system-version"
                        && let Some((system, version)) = s(&item["valueUri"]).split_once('|')
                    {
                        versions.insert(system.to_owned(), version.to_owned());
                    }
                }
            }
        }
    }
    if !versions.is_empty() {
        let mut used = false;
        for name in ["input/intro-notes", "input/pagecontent", "input/includes"] {
            let dir = root.join(name);
            for f in files::tree(&dir)? {
                if fs::read_to_string(dir.join(f)).is_ok_and(|s| s.contains("expansion-params")) {
                    used = true;
                    break;
                }
            }
        }
        if !used {
            finding(
                &mut p.report,
                "ig.ini",
                "warning",
                "unused-fragment",
                "expansion-params.xhtml",
                "The expansion parameters are not included in a guide page.".into(),
            );
        }
    }
    let mut systems = BTreeMap::new();
    let mut names = BTreeMap::new();
    for r in p.resources.values() {
        if r.data["resourceType"] == "CodeSystem" {
            systems.insert(s(&r.data["url"]).to_owned(), r.data.clone());
        }
    }
    let mut imports = BTreeMap::new();
    let mut wanted = BTreeSet::new();
    for r in p.resources.values() {
        for inc in rows(&r.data["compose"]["include"]).chain(rows(&r.data["compose"]["exclude"])) {
            for url in rows(&inc["valueSet"]) {
                wanted.insert(s(url).split('|').next().unwrap());
            }
            wanted.insert(s(&inc["system"]));
        }
    }
    // Use only packages selected by this build, never all installed releases.
    let mut packages = vec!["hl7.fhir.r4.core#4.0.1".to_string()];
    for dep in rows(&p.guide["dependsOn"]) {
        if let (Some(name), Some(version)) = (dep["packageId"].as_str(), dep["version"].as_str())
            && crate::package::token(name)
            && crate::package::token(version)
        {
            packages.push(format!("{name}#{version}"));
        }
    }
    // Match the publisher's default terminology package for unversioned
    // references, retaining transitive dependencies for external systems.
    let mut seen = BTreeSet::new();
    let mut publication_terminology = (!packages
        .iter()
        .any(|id| id.starts_with("hl7.terminology.r4#")))
    .then(|| "hl7.terminology.r4#7.6.0".to_string());
    loop {
        // Only the guide's dependency closure contributes narrative pages.
        // A supplemental terminology package supplies code content only.
        let supplemental = publication_terminology.is_some();
        let Some(id) = publication_terminology.take().or_else(|| packages.pop()) else {
            break;
        };
        if !supplemental && !seen.insert(id.clone()) {
            continue;
        }
        let dir = cache.join(id).join("package");
        let index = dir.join(".index.json");
        if !index.is_file() || index.is_symlink() {
            continue;
        }
        let manifest = dir.join("package.json");
        if !supplemental
            && manifest.is_file()
            && !manifest.is_symlink()
            && let Some(deps) = read_json(&manifest)?["dependencies"].as_object()
        {
            for (pkg, ver) in deps {
                if crate::package::token(pkg) && crate::package::token(s(ver)) {
                    packages.push(format!("{}#{}", pkg, s(ver)));
                }
            }
        }
        let idx = read_json(&index)?;
        for item in rows(&idx["files"]) {
            let filename = s(&item["filename"]);
            if !crate::package::token(filename) {
                continue;
            }
            let path = dir.join(filename);
            if item["resourceType"] == "ValueSet"
                && wanted.contains(s(&item["url"]))
                && path.is_file()
                && !path.is_symlink()
            {
                let vs = read_json(&path)?;
                imports.entry(s(&vs["url"]).to_owned()).or_insert(vs);
            }
            if item["resourceType"] == "CodeSystem"
                && wanted.contains(s(&item["url"]))
                && path.is_file()
                && !path.is_symlink()
            {
                let cs = read_json(&path)?;
                systems.entry(s(&cs["url"]).into()).or_insert(cs);
            }
            if !supplemental
                && item["resourceType"] == "NamingSystem"
                && path.is_file()
                && !path.is_symlink()
            {
                let ns = read_json(&path)?;
                for uid in rows(&ns["uniqueId"]) {
                    let uri = s(&uid["value"]);
                    if uid["type"] == "uri" && uri.starts_with("urn:oid:") {
                        let page = format!("NamingSystem-{}.html", s(&ns["id"]));
                        names.insert(uri.to_owned(), page);
                    }
                }
            }
        }
    }
    let mut expanded = BTreeMap::new();
    for r in p.resources.values() {
        let v = &r.data;
        if v["resourceType"] != "ValueSet"
            || v["expansion"].is_object()
            || !v["compose"]["include"].is_array()
        {
            continue;
        }
        let loc = format!("ValueSet.where(id = '{}')", s(&v["id"]));
        match expansion::expand(v, &systems, &imports, &versions) {
            Ok(codes) => {
                expanded.insert(
                    s(&v["url"]).into(),
                    json!({"timestamp":now.to_rfc3339(),"total":codes.len(),"contains":codes}),
                );
            }
            Err(expansion::Failure::Missing(key)) => finding(
                &mut p.report,
                &r.file,
                "warning",
                "expansion-system",
                &loc,
                format!("No local definition for {key}. Expansion is unavailable."),
            ),
            Err(expansion::Failure::Server(key))
                if rows(&v["compose"]["exclude"]).next().is_some()
                    && rows(&v["compose"]["include"]).any(|i| {
                        i["system"] == key && i["filter"].is_null() && i["concept"].is_null()
                    }) =>
            {
                finding(
                    &mut p.report,
                    &r.file,
                    "warning",
                    "expansion-system",
                    &loc,
                    format!("Cannot expand the whole system {key} with exclusions offline."),
                );
            }
            Err(expansion::Failure::Server(key)) => {
                for (code, target) in [
                    ("expansion-server", "the HTML expansion table"),
                    ("expansion-download", "the downloadable expansion bundle"),
                ] {
                    finding(
                        &mut p.report,
                        &r.file,
                        "error",
                        code,
                        &loc,
                        format!(
                            "No terminology server available for {key}. Cannot generate {target}."
                        ),
                    );
                }
            }
        }
    }
    Ok((names, expanded))
}

pub(super) fn inputs(p: &mut Project, out: &Path, guide: &Guide, names: &Parts) {
    let declared_terminology = p
        .report
        .dependencies
        .iter()
        .any(|dep| dep.starts_with("hl7.terminology.r4#"));
    for r in p.resources.values() {
        let v = &r.data;
        let kind = s(&v["resourceType"]);
        let path = format!("{kind}.text.div");
        let file = &r.file;
        let mut links = BTreeSet::new();
        for cap in LINK.captures_iter(s(&v["text"]["div"])) {
            links.insert(cap[1].to_owned());
        }
        if kind == "OperationDefinition" {
            for param in rows(&v["parameter"]) {
                for cap in LINK.captures_iter(&maki_site::markdown(s(&param["documentation"]))) {
                    links.insert(cap[1].to_owned());
                }
            }
        }
        for url in &links {
            if guide.urls.contains(url) {
                finding(
                    &mut p.report,
                    file,
                    "warning",
                    "narrative-canonical",
                    &path,
                    format!("Canonical reference {url} can lead to a different release."),
                );
            }
        }
        let mut check_target = |target: String| {
            let (name, fragment) = target.split_once('#').unwrap_or((&target, ""));
            let found = if safe(name) {
                let f = out.join("en").join(name);
                f.is_file()
                    && (fragment.is_empty()
                        || fs::read_to_string(f).is_ok_and(|text| {
                            text.contains(&format!("id=\"{fragment}\""))
                                || text.contains(&format!("name=\"{fragment}\""))
                        }))
            } else {
                false
            };
            if !found {
                finding(
                    &mut p.report,
                    file,
                    "error",
                    "narrative-target",
                    &path,
                    format!("The narrative target {target} has no local page or anchor."),
                );
            }
        };
        if kind == "StructureDefinition" {
            for e in rows(&v["differential"]["element"]) {
                let b = &e["binding"];
                for cap in LINK.captures_iter(&maki_site::markdown(s(&b["description"]))) {
                    if guide.local(&cap[1]) {
                        check_target(cap[1].into());
                    }
                }
                if let Some(t) = s(&b["valueSet"])
                    .split('|')
                    .next()
                    .unwrap_or_default()
                    .strip_prefix("http://terminology.hl7.org/ValueSet/")
                {
                    check_target(format!("ValueSet-{t}.html"));
                }
            }
        }
        if let Some(t) =
            s(&v["class"]["system"]).strip_prefix("http://terminology.hl7.org/CodeSystem/")
        {
            check_target(format!(
                "CodeSystem-{t}.html#{t}-{}",
                s(&v["class"]["code"])
            ));
        }
        if v["text"]["div"].is_string() && v["url"].is_null() {
            for id in rows(&v["identifier"]) {
                if let Some(page) = names.get(s(&id["system"]))
                    && (!declared_terminology || links.contains(page))
                {
                    check_target(page.clone());
                }
            }
        }
        if kind != "ValueSet" || v["expansion"].is_object() {
            continue;
        }
        for inc in rows(&v["compose"]["include"]) {
            if let Some(t) =
                s(&inc["system"]).strip_prefix("http://terminology.hl7.org/CodeSystem/")
            {
                let page = format!("CodeSystem-{t}.html");
                if declared_terminology
                    && !links.contains(&page)
                    && links.iter().any(|url| {
                        url.starts_with("http://terminology.hl7.org/") && url.ends_with(&page)
                    })
                {
                    continue;
                }
                check_target(page);
                for c in rows(&inc["concept"]) {
                    check_target(format!("CodeSystem-{t}.html#{t}-{}", s(&c["code"])));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn group_duplicate_ids_by_page_separately_from_named_anchors() {
        let guide = Guide {
            prefix: "https://example.org/ig/".into(),
            urls: BTreeSet::new(),
        };
        let mut report = Project::load(Path::new("fixtures/r4")).unwrap().report;
        report.issues.clear();
        guide.page(&mut report,"index.html",r#"<i id="a"></i><i id="b"></i><i id="a"></i><i id="b"></i><a name="a"></a><a name="a"></a>"#,false);
        let paths: Vec<_> = report
            .issues
            .iter()
            .filter(|i| i.code == "duplicate-anchor")
            .map(|i| i.path.as_str())
            .collect();
        assert_eq!(paths, ["a, b", "a"]);
    }

    #[test]
    fn canonical_boundary_and_local_assets() {
        let guide = Guide {
            prefix: "https://example.org/ig/".into(),
            urls: BTreeSet::new(),
        };
        assert!(guide.local("https://example.org/ig/STU1/index.html"));
        assert!(!guide.local("https://example.org/ig/history.html"));
        assert!(!guide.local("https://example.org/ig-old/STU1/index.html"));
        assert!(!guide.local("Patient-example.html"));
    }
}
