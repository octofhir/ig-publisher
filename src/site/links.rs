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
/// Check the rendered English guide. Never follow links or read outside staging.
pub(crate) fn audit(out: &Path, p: &mut Project, root: &Path, names: &Parts) -> Result<()> {
    let guide = inspection::Guide::new(p);
    inspection::inputs(p, out, &guide, names);
    let report = &mut p.report;
    let attr = Regex::new(r#"(?i)\s(href|src|name|id)\s*=\s*["']([^"'<>]+)["']"#)?;
    let comment = Regex::new(r"(?s)<!--.*?-->")?;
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
        let text = fs::read_to_string(out.join(&path))?;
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
