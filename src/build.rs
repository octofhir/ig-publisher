use crate::{Report, package, project::Project, snapshot, validation};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
};

const TOOL: &str = concat!("igpub ", env!("CARGO_PKG_VERSION"));
const OUTPUTS: [&str; 5] = [
    "package.tgz",
    "package.manifest.json",
    "qa.html",
    "qa.txt",
    "qa.json",
];

fn prepare(out: &Path) -> Result<()> {
    let marker = out.join(".igpub");
    ensure!(!marker.is_symlink(), "invalid output marker");
    let managed = marker.try_exists()?;
    if managed {
        ensure!(
            fs::read_to_string(&marker)? == "igpub-v1\n",
            "unknown output marker"
        );
    }
    let mut existing = vec![];
    for name in OUTPUTS {
        let path = out.join(name);
        ensure!(!path.is_symlink(), "refusing output symlink {name}");
        if path.try_exists()? {
            ensure!(path.is_file(), "expected file {name}");
            existing.push(path);
        }
    }
    if managed {
        crate::site::remove_previous(out)?;
    }
    if !managed {
        ensure!(
            existing.is_empty(),
            "unmanaged publisher output exists, use a clean project copy"
        );
        use std::io::Write;
        fs::File::create_new(marker)?.write_all(b"igpub-v1\n")?;
    }
    for file in existing {
        fs::remove_file(file)?;
    }
    Ok(())
}

fn qa(p: &Project, out: &Path, now: DateTime<Utc>, suppressed: &[crate::Issue]) -> Result<()> {
    let r = &p.report;
    let ig = &p.guide;
    let broken = r
        .issues
        .iter()
        .filter(|i| matches!(i.code.as_str(), "broken-link" | "canonical-target"))
        .count();
    let mut data = json!({"tool":TOOL,"package-id":ig["packageId"],"ig-ver":ig["version"],"version":"4.0.1",
        "url":ig["url"],"name":ig["name"],"title":ig["title"],"description":ig["description"].as_str().unwrap_or_default(),"status":ig["status"],
        "date":now.to_rfc2822(),"dateISO8601":now.to_rfc3339(),"errs":r.error_count()-broken,
        "warnings":r.count("warning"),"hints":r.count("information"),"broken-links":broken,"suppressed-hints":suppressed.iter().filter(|i|i.severity=="information").count(),"suppressed-warnings":suppressed.iter().filter(|i|i.severity=="warning").count(),"suppressed":suppressed,
        "scope":r.scope,"checked":r.checked,"issues":r.issues});
    if let Some(date) = ig.get("date") {
        data["ig-date"] = date.clone();
    }
    fs::write(out.join("qa.json"), serde_json::to_vec_pretty(&data)?)?;
    let text = format!("{TOOL} | {}\n{r}", now.to_rfc3339());
    fs::write(out.join("qa.txt"), &text)?;
    let escaped = html_escape::encode_text(&text);
    fs::write(
        out.join("qa.html"),
        format!(
            r#"<!doctype html><html lang="en"><meta charset="utf-8"><title>IG validation</title>
<style>body{{max-width:72rem;margin:3rem auto;font:1rem system-ui}}pre{{white-space:pre-wrap;overflow-wrap:anywhere;line-height:1.6}}</style>
<h1>IG validation</h1><pre>{escaped}</pre></html>"#
        ),
    )?;
    Ok(())
}

async fn generate(
    root: &Path,
    out: &Path,
    cache: &Path,
    packages: &[PathBuf],
    no_sushi: bool,
    site: bool,
) -> Result<Report> {
    let mut p = Project::load(root)?;
    ensure!(
        !p.report.fsh || no_sushi,
        "generate FSH first and pass --no-sushi to use existing inputs"
    );
    ensure!(
        p.report.error_count() == 0,
        "invalid project inputs:\n{}",
        p.report
    );
    p.report.scope =
        "R4 JSON resources and guide (offline, no template scripts, external TX or link checks)";
    let now = match std::env::var("SOURCE_DATE_EPOCH") {
        Ok(epoch) => {
            DateTime::from_timestamp(epoch.parse()?, 0).context("invalid SOURCE_DATE_EPOCH")?
        }
        Err(_) => Utc::now(),
    };
    package::inherit_metadata(&mut p, now);
    snapshot::repair_slice_ids(&mut p)?;
    let deps = validation::load_dependencies(packages, &p, Some(cache))?;
    let generated = crate::narrative::generate(&mut p, cache);
    validation::run(&mut p, &deps, true).await?;
    validation::publication_checks(&mut p);
    crate::qa::metadata(&mut p, &deps);
    crate::messages::check(&mut p, &deps, cache)?;
    crate::messages::menu(&mut p, root)?;
    if packages.is_empty() {
        crate::messages::dependency_age(&mut p, cache, now.date_naive());
    }
    let versions = crate::canonical::pins(&p, &deps, cache)?;
    snapshot::expand(&mut p, &deps, cache, &versions)?;
    crate::canonical::apply(&mut p, &versions)?;
    crate::terminology::check(&mut p, &deps, cache)?;
    crate::publication::check(&mut p, cache, root)?;
    crate::publication::jira(&mut p, root)?;
    p.report.issues.sort();
    crate::site::profile_narratives(&mut p, cache, &generated);
    package::write(&p, out, now, site)?;
    let suppressed = crate::messages::suppress(&mut p, root)?;
    if site {
        p.report.scope = "R4 JSON resources, HL7 site via Maki (offline, no external TX)";
        crate::site::render(&mut p, root, cache, &out.join("site"), now, &generated)?;

        p.report.issues.sort();
    }
    qa(&p, out, now, &suppressed)?;
    if site {
        crate::site::archive_site(out)?;
    }
    Ok(p.report)
}

/// Assemble an offline R4 package. Return QA findings separately from build failures.
pub async fn build(
    path: &Path,
    cache: &Path,
    packages: &[PathBuf],
    no_sushi: bool,
) -> Result<Report> {
    build_with_site(path, cache, packages, no_sushi, false).await
}

pub async fn build_with_site(
    path: &Path,
    cache: &Path,
    packages: &[PathBuf],
    no_sushi: bool,
    site: bool,
) -> Result<Report> {
    let root = Project::root(path)?;
    let out = root.join("output");
    ensure!(!out.is_symlink(), "output must not be a symlink");
    fs::create_dir_all(&out)?;
    let lock_path = out.join(".igpub.lock");
    ensure!(!lock_path.is_symlink(), "invalid output lock");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_path)?;
    lock.try_lock()
        .context("output is already locked for a build")?;
    prepare(&out)?;
    let result = async {
        let stage = tempfile::tempdir_in(&root)?;
        let report = generate(&root, stage.path(), cache, packages, no_sushi, site).await?;
        if site {
            crate::site::publish(&stage.path().join("site"), &out)?;
        }
        // Publish QA last. No previous successful artifacts may survive a failed run.
        for name in OUTPUTS {
            fs::rename(stage.path().join(name), out.join(name))?;
        }
        Ok::<_, anyhow::Error>(report)
    }
    .await;
    if let Err(err) = &result {
        prepare(&out)?;
        fs::write(
            out.join("qa.json"),
            serde_json::to_vec_pretty(&json!({"tool":TOOL,"exception":format!("{err:#}")}))?,
        )?;
    }
    result
}
