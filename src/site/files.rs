use super::*;
use walkdir::WalkDir;

const LEDGER: &str = ".igpub-site.json";

pub(super) fn tree(src: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    if !src.exists() {
        return Ok(files);
    }
    for entry in WalkDir::new(src)
        .follow_root_links(false)
        .sort_by_file_name()
    {
        let e = entry?;
        ensure!(
            !e.file_type().is_symlink(),
            "unexpected site symlink {}",
            e.path().display()
        );
        if e.file_type().is_file() {
            files.push(e.path().strip_prefix(src)?.into());
        }
    }
    Ok(files)
}
fn target(out: &Path, path: &Path) -> Result<PathBuf> {
    let mut dest = out.to_owned();
    for c in path.components() {
        ensure!(
            matches!(c, std::path::Component::Normal(_)),
            "invalid site path"
        );
        dest.push(c);
        ensure!(
            !dest.is_symlink(),
            "refusing output symlink {}",
            dest.display()
        );
    }
    ensure!(
        path.file_name().is_some()
            && !path.starts_with(".igpub.lock")
            && !path.starts_with(".igpub"),
        "invalid site entry"
    );
    Ok(dest)
}

pub(crate) fn remove_previous(out: &Path) -> Result<()> {
    let ledger = target(out, Path::new(LEDGER))?;
    if !ledger.exists() {
        return Ok(());
    }
    let files: Vec<PathBuf> = serde_json::from_reader(fs::File::open(&ledger)?)?;
    for file in files {
        let dest = target(out, &file)?;
        if dest.is_file() {
            fs::remove_file(dest)?;
        }
    }
    fs::remove_file(ledger)?;
    Ok(())
}
pub(crate) fn publish(stage: &Path, out: &Path) -> Result<()> {
    let files = tree(stage)?;
    for f in &files {
        let dest = target(out, f)?;
        ensure!(
            !dest.exists(),
            "refusing to replace unmanaged {}",
            dest.display()
        );
    }
    let ledger = target(out, Path::new(LEDGER))?;
    let mut writer = fs::File::create_new(ledger)?;
    serde_json::to_writer(&mut writer, &files)?;
    for f in files {
        let dest = out.join(&f);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::rename(stage.join(f), dest)?;
    }
    Ok(())
}
pub(super) fn dual(out: &Path, path: &Path, bytes: &[u8]) -> Result<()> {
    let root = target(out, path)?;
    let en = target(&out.join("en"), path)?;
    for dest in [&root, &en] {
        fs::create_dir_all(dest.parent().unwrap())?;
        if dest.exists() {
            fs::remove_file(dest)?;
        }
    }
    fs::write(&root, bytes)?;
    fs::hard_link(&root, &en).or_else(|_| fs::copy(&root, &en).map(|_| ()))?;
    Ok(())
}
pub(super) fn page(out: &Path, name: &str, html: String) -> Result<()> {
    ensure!(
        safe(name) && name.ends_with(".html"),
        "unsafe page name {name}"
    );
    let redirect = format!(
        r#"<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><title>Redirect File</title></head><body data-langs="en"><a href="en/{name}">English</a><script>location.replace("en/{name}"+location.search+location.hash)</script></body></html>"#
    );
    fs::write(out.join(name), redirect)?;
    let html = super::links::finish(&html);
    fs::write(out.join("en").join(name), html)?;
    Ok(())
}
pub(super) fn bundle(out: &Path, group: &str, kind: &str, names: &[String]) -> Result<()> {
    use std::io::Write;
    let mut file = zip::ZipWriter::new(fs::File::create(out.join(format!("{group}.{kind}.zip")))?);
    if group == "definitions" {
        let package = fs::File::open(out.parent().unwrap().join("package.tgz"))?;
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(package));
        for entry in archive.entries()? {
            let mut entry = entry?;
            if entry.path()?.ends_with("other/spec.internals") {
                file.start_file("spec.internals", zip::write::SimpleFileOptions::default())?;
                std::io::copy(&mut entry, &mut file)?;
                break;
            }
        }
    }
    for stem in names {
        let name = format!("{stem}.{kind}");
        file.start_file(&name, zip::write::SimpleFileOptions::default())?;
        file.write_all(&fs::read(out.join(name))?)?;
    }
    file.finish()?;
    Ok(())
}

pub(crate) fn archive_site(stage: &Path) -> Result<()> {
    let dir = stage.join("site");
    let mut archive = zip::ZipWriter::new(fs::File::create(stage.join("full-ig.zip"))?);
    let options = zip::write::SimpleFileOptions::default().compression_level(Some(2));
    for f in tree(&dir)? {
        archive.start_file(
            format!("site/{}", f.to_string_lossy().replace('\\', "/")),
            options,
        )?;
        std::io::copy(&mut fs::File::open(dir.join(f))?, &mut archive)?;
    }
    for f in [
        "qa.html",
        "qa.json",
        "qa.txt",
        "package.tgz",
        "package.manifest.json",
    ] {
        archive.start_file(format!("site/{f}"), options)?;
        std::io::copy(&mut fs::File::open(stage.join(f))?, &mut archive)?;
    }
    archive.finish()?;
    fs::rename(stage.join("full-ig.zip"), dir.join("full-ig.zip"))?;
    Ok(())
}
