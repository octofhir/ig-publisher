use super::*;
use regex::{Captures, Regex};
use std::sync::LazyLock;

pub(super) fn finish(html: &str) -> String {
    static DOWNLOAD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"href="([A-Za-z0-9._-]+\.(?:zip|xlsx|tgz|sch|csv))""#).unwrap()
    });
    static TITLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"<h([3-6])>([^<]+)</h[3-6]>").unwrap());
    let html = DOWNLOAD.replace_all(html, r#"href="../$1""#);
    let mut seen = BTreeSet::new();
    TITLE
        .replace_all(&html, |c: &Captures| {
            let slug = html_escape::decode_html_entities(&c[2])
                .trim()
                .to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric() || matches!(*c, '-' | '_' | ' '))
                .collect::<String>()
                .replace(' ', "-");
            if slug.is_empty()
                || !seen.insert(slug.clone())
                || html.contains(&format!("id=\"{slug}\""))
            {
                return c[0].to_owned();
            }
            format!("<h{} id=\"{slug}\">{}</h{}>", &c[1], &c[2], &c[1])
        })
        .into_owned()
}
// Version directories in HL7 history pages are external publications.
// Keep every occurrence visible in the audit without fetching remote URLs.
pub(super) fn archived(path: &str) -> bool {
    static RELEASE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(?:(?:STU|DSTU|R)[0-9]+(?:\.[0-9]+)*|[0-9]+\.[0-9]+\.[0-9]+|[0-9]{4}(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec))(?:/|[?#]|$)"
    ).unwrap()
    });
    RELEASE.is_match(path) && !path.split('/').any(|part| matches!(part, ".." | "."))
}

fn local_destination(out: &Path, path: &str) -> Option<String> {
    let (file, fragment) = path.split_once('#').unwrap_or((path, ""));
    if !safe(file) || !file.ends_with(".html") {
        return None;
    }
    let page = out.join("en").join(file);
    if !page.is_file() || page.is_symlink() {
        return None;
    }
    if fragment.is_empty() {
        return Some(file.to_owned());
    }
    if !safe(fragment) {
        return None;
    }
    let text = fs::read_to_string(page).ok()?;
    static ANCHOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)\s(?:id|name)=["']([^"'<>]+)["']"#).unwrap());
    static HEADING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)<h[1-6]\b[^>]*\bid=["']([^"'<>]+)["'][^>]*>([^<>]+)</h[1-6]>"#).unwrap()
    });
    let normalized = |s: &str| {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect::<String>()
    };
    let wanted = normalized(fragment);
    let mut matches = BTreeSet::new();
    for cap in ANCHOR.captures_iter(&text) {
        if &cap[1] == fragment {
            return Some(path.into());
        }
        if !wanted.is_empty() && safe(&cap[1]) && normalized(&cap[1]) == wanted {
            matches.insert(cap[1].to_string());
        }
    }
    for cap in HEADING.captures_iter(&text) {
        if !wanted.is_empty() && safe(&cap[1]) && normalized(&cap[2]) == wanted {
            matches.insert(cap[1].to_string());
        }
    }
    // Never guess between competing heading aliases. The original URL
    // will be checked and reported as unresolved by Guide::page.
    if matches.len() != 1 {
        return None;
    }
    Some(format!("{file}#{}", matches.first()?))
}

#[derive(Default, serde::Serialize)]
struct PublicationLinks {
    rewritten: BTreeMap<String, BTreeMap<String, String>>,
    unchecked_releases: BTreeMap<String, BTreeMap<String, usize>>,
    #[serde(skip)]
    cache: BTreeMap<String, Option<String>>,
}
impl PublicationLinks {
    fn rewrite(&mut self, guide: &inspection::Guide, out: &Path, file: &str, text: &str) -> String {
        inspection::LINK
            .replace_all(text, |cap: &Captures| {
                let href = html_escape::decode_html_entities(&cap[1]);
                let Some(path) = guide.page_path(&href) else {
                    return cap[0].to_string();
                };
                if archived(path) {
                    *self
                        .unchecked_releases
                        .entry(file.into())
                        .or_default()
                        .entry(href.into_owned())
                        .or_default() += 1;
                    return cap[0].to_string();
                }
                let Some(target) = self
                    .cache
                    .entry(path.into())
                    .or_insert_with(|| local_destination(out, path))
                else {
                    return cap[0].to_string();
                };
                self.rewritten
                    .entry(file.into())
                    .or_default()
                    .insert(href.into_owned(), target.clone());
                let offset = cap.get(1).unwrap().start() - cap.get(0).unwrap().start();
                format!(
                    "{}{}{}",
                    &cap[0][..offset],
                    target,
                    &cap[0][offset + cap[1].len()..]
                )
            })
            .into_owned()
    }
}

/// Check the rendered English guide. Never follow links or read outside staging.
pub(crate) fn audit(out: &Path, p: &mut Project, root: &Path, names: &Parts) -> Result<()> {
    let guide = inspection::Guide::new(p);
    inspection::inputs(p, out, &guide, names);
    let report = &mut p.report;
    let attr = Regex::new(r#"(?i)\s(href|src|name|id)\s*=\s*["']([^"'<>]+)["']"#)?;
    let comment = Regex::new(r"(?s)<!--.*?-->")?;
    let mut publications = PublicationLinks::default();
    let mut paths = BTreeSet::new();
    let mut anchors = BTreeMap::new();
    let mut links = BTreeSet::new();
    let base = url::Url::parse("https://igpub.invalid/")?;
    for path in files::tree(out)? {
        let file = path.to_string_lossy().replace('\\', "/");
        paths.insert(file.clone());
        if file.ends_with(".details")
            && fs::read_to_string(out.join(&path))?
                .trim_start()
                .starts_with('<')
        {
            report.issues.push(crate::Issue {
                file: file.clone(),
                severity: "warning",
                code: "html-content-type".into(),
                path: String::new(),
                message: "File starts with markup but has no HTML extension.".into(),
            });
        }
        if file.ends_with(".html")
            && file.contains('/')
            && root
                .join("input/images")
                .join(file.strip_prefix("en/").unwrap_or(&file))
                .is_file()
        {
            guide.page(report, &file, &fs::read_to_string(out.join(&path))?, true);
            continue;
        }
        if !file.starts_with("en/") || !file.ends_with(".html") || file.matches('/').count() != 1 {
            continue;
        }
        let mut ids = BTreeSet::new();
        let source = base.join(&file)?;
        let original = fs::read_to_string(out.join(&path))?;
        let text = publications.rewrite(&guide, out, &file, &original);
        if text != original {
            fs::write(out.join(&path), &text)?;
        }
        guide.page(report, &file, &text, false);
        for c in attr.captures_iter(&comment.replace_all(&text, "")) {
            let value = html_escape::decode_html_entities(c[2].trim()).into_owned();
            if c[1].eq_ignore_ascii_case("id") || c[1].eq_ignore_ascii_case("name") {
                ids.insert(value);
                continue;
            }
            if value == "#" || value.is_empty() {
                continue;
            }
            let Ok(target) = source.join(&value) else {
                continue;
            };
            if target.origin() != base.origin() {
                continue;
            }
            let decode = |s: &str| {
                percent_encoding::percent_decode_str(s)
                    .decode_utf8_lossy()
                    .into_owned()
            };
            links.insert((
                file.clone(),
                decode(target.path().trim_start_matches('/')),
                decode(target.fragment().unwrap_or_default()),
            ));
        }
        anchors.insert(file, ids);
    }
    fs::write(
        out.join("link-audit.json"),
        serde_json::to_vec_pretty(&publications)?,
    )?;
    paths.insert("link-audit.json".into());
    paths.extend(
        [
            "qa.html",
            "qa.json",
            "qa.txt",
            "package.tgz",
            "package.manifest.json",
            "full-ig.zip",
        ]
        .map(String::from),
    );
    for (file, path, id) in links {
        let missing = !paths.contains(&path);
        let broken = !id.is_empty() && anchors.get(&path).is_some_and(|ids| !ids.contains(&id));
        if missing || broken {
            let target = if id.is_empty() {
                path
            } else {
                format!("{path}#{id}")
            };
            report.issues.push(crate::Issue {
                file,
                severity: "error",
                code: "broken-link".into(),
                path: target.clone(),
                message: format!("Unresolved local link to {target}"),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_paths_do_not_mask_local_errors() {
        for path in [
            "STU3.1.1/index.html",
            "R4/Patient.html",
            "2022Jan",
            "1.2.0#history",
        ] {
            assert!(archived(path), "{path}");
        }
        for path in [
            "STUDY/index.html",
            "STU4.html",
            "STU4/../current.html",
            "missing.html",
            "2023Page",
        ] {
            assert!(!archived(path), "{path}");
        }
    }
    #[test]
    fn link_to_exact_anchor_or_unambiguous_heading_only() {
        let temp = tempfile::tempdir().unwrap();
        let en = temp.path().join("en");
        fs::create_dir(&en).unwrap();
        fs::write(
            en.join("page.html"),
            r#"<h3 id="p">Formal Views</h3><i id="value-sets"></i><i id="a-b"></i><i id="ab"></i>"#,
        )
        .unwrap();
        let resolve = |s| local_destination(temp.path(), s);
        assert_eq!(resolve("page.html#formal-views").unwrap(), "page.html#p");
        assert_eq!(
            resolve("page.html#valuesets").unwrap(),
            "page.html#value-sets"
        );
        assert_eq!(resolve("page.html#ab").unwrap(), "page.html#ab");
        for invalid in [
            "page.html#A-B",
            "page.html#missing",
            "missing.html",
            "../page.html",
            "%2e%2e/page.html",
        ] {
            assert!(resolve(invalid).is_none(), "{invalid}");
        }
    }
}
