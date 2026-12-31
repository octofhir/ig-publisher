use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::{TempDir, tempdir};

fn run(dir: &Path, cmd: &str, more: &[&str], status: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_igpub"))
        .arg(cmd)
        .arg(dir)
        .arg("--json")
        .args(more)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(status), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn copy_tree(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for item in fs::read_dir(src).unwrap() {
        let entry = item.unwrap();
        let to = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), to).unwrap();
        }
    }
}
fn fixture(name: &str) -> TempDir {
    let t = tempdir().unwrap();
    let src = Path::new("fixtures").join(name);
    fs::copy(src.join("ig.ini"), t.path().join("ig.ini")).unwrap();
    copy_tree(&src.join("input"), &t.path().join("input"));
    t
}
fn edit(path: PathBuf, f: impl FnOnce(&mut Value)) {
    let mut v: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    f(&mut v);
    fs::write(path, serde_json::to_vec(&v).unwrap()).unwrap();
}

#[test]
fn inspect_is_read_only() {
    let t = fixture("r4");
    let output = t.path().join("output");
    fs::create_dir(&output).unwrap();
    fs::write(output.join("qa.json"), "previous").unwrap();
    let v = run(&t.path().join("ig.ini"), "doctor", &[], 0);
    assert_eq!(v["resources"], 8);
    assert_eq!(v["package_id"], "example.clinic");
    assert_eq!(
        fs::read_to_string(output.join("qa.json")).unwrap(),
        "previous"
    );
    assert!(!t.path().join("temp").exists());
}

#[test]
fn checks_inherited_minimum_and_local_slice() {
    let t = fixture("r4");
    let v = run(t.path(), "check", &[], 1);
    assert_eq!(v["checked"], 4);
    let issues = v["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 2);
    assert!(
        issues[0]["file"]
            .as_str()
            .unwrap()
            .ends_with("missing-date.json")
    );
    assert_eq!(issues[0]["code"], "FS1011");
    assert_eq!(issues[1]["path"], "Patient.identifier");
    assert_eq!(issues[1]["code"], "FS1009");
    edit(
        t.path().join("input/examples/Patient-missing-date.json"),
        |p| p["birthDate"] = json!("1999-10-10"),
    );
    edit(
        t.path().join("input/examples/Patient-missing-local.json"),
        |p| p["identifier"][0]["system"] = json!("https://example.org/fhir/clinic/id/local"),
    );
    let fixed = run(t.path(), "check", &[], 0);
    assert_eq!(fixed["issues"], json!([]));
    assert!(!t.path().join("output").exists());
}

#[test]
fn consumer_requires_an_exact_package_and_honors_example_canonical() {
    let t = fixture("consumer");
    let package = tempdir().unwrap();
    copy_tree(Path::new("fixtures/r4/input/resources"), package.path());
    let args = ["--package-dir", package.path().to_str().unwrap()];
    let manifest = package.path().join("package.json");
    fs::write(&manifest, r#"{"name":"example.clinic","version":"1.0.0"}"#).unwrap();
    let missing = run(t.path(), "check", &args, 2);
    assert!(
        missing["error"]
            .as_str()
            .unwrap()
            .contains("example.clinic#0.1.0")
    );
    edit(manifest, |p| p["version"] = json!("0.1.0"));
    let v = run(t.path(), "check", &args, 0);
    assert_eq!(v["checked"], 1);
    edit(t.path().join("input/examples/Patient-reader.json"), |p| {
        let obj = p.as_object_mut().unwrap();
        obj.remove("meta");
        obj.remove("birthDate");
    });
    assert_eq!(
        run(t.path(), "check", &args, 1)["issues"][0]["code"],
        "FS1011"
    );
}

#[test]
fn rejects_missing_and_cyclic_bases() {
    let t = fixture("r4");
    let parent = t
        .path()
        .join("input/resources/StructureDefinition-dated-patient.json");
    edit(parent.clone(), |v| {
        v["baseDefinition"] = json!("https://example.org/absent")
    });
    assert!(
        run(t.path(), "check", &[], 2)["error"]
            .as_str()
            .unwrap()
            .contains("missing baseDefinition")
    );
    edit(parent, |v| {
        v["baseDefinition"] =
            json!("https://example.org/fhir/clinic/StructureDefinition/clinic-patient")
    });
    assert!(
        run(t.path(), "check", &[], 2)["error"]
            .as_str()
            .unwrap()
            .contains("cyclic")
    );
}

#[test]
fn rejects_duplicate_json_and_missing_resources() {
    let t = fixture("r4");
    fs::write(
        t.path().join("input/examples/Patient-both.json"),
        r#"{"id":"x","id":"y"}"#,
    )
    .unwrap();
    let v = run(t.path(), "doctor", &[], 1);
    let issues = v["issues"].as_array().unwrap();
    for code in ["invalid-json", "missing-resource"] {
        assert!(issues.iter().any(|i| i["code"] == code));
    }
}

#[test]
fn reads_fsh_config_without_migration() {
    let t = tempdir().unwrap();
    fs::create_dir_all(t.path().join("input/fsh")).unwrap();
    fs::write(
        t.path().join("ig.ini"),
        "\u{feff}[IG]\r\nig=fsh-generated\\resources\\ig.json\r\ntemplate=#local\r\n",
    )
    .unwrap();
    fs::write(
        t.path().join("sushi-config.yaml"),
        "id: example.demo\nfhirVersion: [4.0.1]\ndependencies:\n  hl7.fhir.us.core: 6.1.0\n",
    )
    .unwrap();
    let v = run(t.path(), "doctor", &[], 1);
    assert_eq!(v["dependencies"], json!(["hl7.fhir.us.core#6.1.0"]));
    assert_eq!(v["template"], "#local");
    assert_eq!(v["issues"][0]["code"], "missing-guide");
    assert!(!t.path().join("maki.yaml").exists());
}

#[test]
fn confines_paths_to_the_project() {
    let t = tempdir().unwrap();
    for input in ["../other.json", r"..\other.json"] {
        fs::write(
            t.path().join("ig.ini"),
            format!("[IG]\nig={input}\ntemplate=x"),
        )
        .unwrap();
        assert!(
            run(t.path(), "doctor", &[], 2)["error"]
                .as_str()
                .unwrap()
                .contains("outside project")
        );
    }
}

#[test]
fn rejects_unsupported_site_template() {
    let guide = fixture("r4");
    let cache = core_cache();
    let error = run(
        guide.path(),
        "-ig",
        &["-package-cache-folder", cache.path().to_str().unwrap()],
        2,
    );
    assert!(error["error"].as_str().unwrap().contains("site requires"));
}

// Minimal snapshot inputs for offline CI. The interop runner uses the real R4 package.
fn core_cache() -> TempDir {
    let cache = tempdir().unwrap();
    let dir = cache.path().join("hl7.fhir.r4.core#4.0.1/package");
    fs::create_dir_all(&dir).unwrap();
    for (name, children) in [
        (
            "Patient",
            vec![
                ("identifier", "*", "Identifier"),
                ("birthDate", "1", "date"),
            ],
        ),
        (
            "Identifier",
            vec![("system", "1", "uri"), ("value", "1", "string")],
        ),
    ] {
        let mut rows = vec![json!({"id":name,"path":name,"min":0,"max":"*"})];
        for (field, max, ty) in children {
            let path = format!("{name}.{field}");
            rows.push(
                json!({"id":path,"path":path,"min":0,"max":max,"type":[{"code":ty}],
                "base":{"path":path,"min":0,"max":max}}),
            );
        }
        let data = json!({"resourceType":"StructureDefinition","version":"4.0.1","type":name,
            "url":format!("http://hl7.org/fhir/StructureDefinition/{name}"),"snapshot":{"element":rows}});
        fs::write(
            dir.join(format!("StructureDefinition-{name}.json")),
            data.to_string(),
        )
        .unwrap();
    }
    cache
}

fn read(path: PathBuf) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn package_contract_and_consumer() {
    let producer = fixture("r4");
    let cache = core_cache();
    let args = ["--package-cache-folder", cache.path().to_str().unwrap()];
    let report = run(producer.path(), "build", &args, 1);
    let out = producer.path().join("output");
    let qa = read(out.join("qa.json"));
    assert_eq!(qa["errs"], 2);
    assert_eq!(qa["checked"], 9);
    assert_eq!(qa["issues"], report["issues"]);
    assert!(
        fs::read_to_string(out.join("qa.html"))
            .unwrap()
            .contains("FS1011")
    );
    assert!(
        fs::read_to_string(out.join("qa.txt"))
            .unwrap()
            .contains("FS1009")
    );
    let dest = cache.path().join("example.clinic#0.1.0");
    let gz = flate2::read::GzDecoder::new(fs::File::open(out.join("package.tgz")).unwrap());
    tar::Archive::new(gz).unpack(&dest).unwrap();
    let dir = dest.join("package");
    let m = read(dir.join("package.json"));
    assert_eq!(m["name"], "example.clinic");
    assert_eq!(m["notForPublication"], true);
    assert_eq!(m["dependencies"]["hl7.fhir.r4.core"], "4.0.1");
    assert_eq!(m["date"], read(out.join("package.manifest.json"))["date"]);
    assert!(dir.join("examples/Patient-valid.json").is_file());
    let index = read(dir.join(".index.json"));
    let db = rusqlite::Connection::open(dir.join(".index.db")).unwrap();
    let count: i64 = db
        .query_row("select count(*) from ResourceList", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 5);
    let files = index["files"].as_array().unwrap();
    assert_eq!(files.len(), 5);
    for file in files {
        let name = file["filename"].as_str().unwrap();
        assert!(dir.join(name).is_file());
        let url: String = db
            .query_row(
                "select Url from ResourceList where FileName=?",
                [name],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(url, file["url"]);
    }
    let sd = read(dir.join("StructureDefinition-clinic-patient.json"));
    let elements = sd["snapshot"]["element"].as_array().unwrap();
    let find = |id: &str| elements.iter().find(|e| e["id"] == id).unwrap();
    assert_eq!(find("Patient.birthDate")["min"], 1);
    assert_eq!(find("Patient.identifier:local")["min"], 1);
    assert_eq!(find("Patient.identifier:regional")["min"], 0);
    for name in ["local", "regional"] {
        let system = find(&format!("Patient.identifier:{name}.system"));
        assert_eq!(
            system["fixedUri"],
            format!("https://example.org/fhir/clinic/id/{name}")
        );
        assert_eq!(system["path"], "Patient.identifier.system");
        assert_eq!(system["base"]["path"], "Identifier.system");
    }
    let summary = read(dir.join("other/validation-summary.json"));
    assert_eq!(summary["Patient/missing-date"]["errors"], 1);
    assert_eq!(summary["Patient/missing-local"]["errors"], 1);
    let outcomes = read(dir.join("other/validation-oo.json"));
    assert_eq!(outcomes["entry"].as_array().unwrap().len(), 4);
    assert_eq!(qa["warnings"], 4);
    assert_eq!(summary["StructureDefinition/dated-patient"]["warnings"], 1);
    assert_eq!(summary["StructureDefinition/clinic-patient"]["warnings"], 0);
    assert_eq!(summary["ValueSet/ward"]["warnings"], 0);
    assert_eq!(summary["CodeSystem/ward"]["warnings"], 0);
    let spec = read(dir.join("other/spec.internals"));
    assert_eq!(
        spec["paths"][format!("{}|0.1.0", sd["url"].as_str().unwrap())],
        "StructureDefinition-clinic-patient.html"
    );
    let consumer = fixture("consumer");
    let clean = run(consumer.path(), "build", &args, 0);
    assert_eq!(clean["checked"], 2);
    assert_eq!(read(consumer.path().join("output/qa.json"))["errs"], 0);
}

#[test]
fn compatibility_exit_and_failed_rebuild() {
    let t = fixture("r4");
    let cache = core_cache();
    let args = [
        "-generation-off",
        "-tx",
        "n/a",
        "-no-sushi",
        "-no-network",
        "-package-cache-folder",
        cache.path().to_str().unwrap(),
    ];
    let out = t.path().join("output");
    run(t.path(), "-ig", &args, 0);
    assert_eq!(read(out.join("qa.json"))["errs"], 2);
    fs::write(out.join("keep.txt"), "untouched").unwrap();
    let lock = fs::OpenOptions::new()
        .write(true)
        .open(out.join(".igpub.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    run(t.path(), "-ig", &args, 2);
    assert!(out.join("package.tgz").is_file());
    drop(lock);
    edit(
        t.path()
            .join("input/resources/StructureDefinition-dated-patient.json"),
        |v| v["differential"]["element"][1]["min"] = json!(2),
    );
    run(t.path(), "-ig", &args, 2);
    assert!(
        read(out.join("qa.json"))["exception"]
            .as_str()
            .unwrap()
            .contains("cardinality")
    );
    assert!(!out.join("package.tgz").exists());
    assert!(!out.join("qa.html").exists());
    assert_eq!(
        fs::read_to_string(out.join("keep.txt")).unwrap(),
        "untouched"
    );
}

#[test]
fn rejects_unmanaged_output_and_missing_core() {
    let t = fixture("r4");
    let out = t.path().join("output");
    fs::create_dir(&out).unwrap();
    fs::write(out.join("qa.json"), "previous").unwrap();
    run(t.path(), "build", &[], 2);
    assert_eq!(fs::read_to_string(out.join("qa.json")).unwrap(), "previous");
    fs::remove_file(out.join("qa.json")).unwrap();
    let v = run(
        t.path(),
        "build",
        &["--package-cache-folder", t.path().to_str().unwrap()],
        2,
    );
    assert!(v["error"].as_str().unwrap().contains("hl7.fhir.r4.core"));
    assert!(!out.join("package.tgz").exists());
}

#[test]
fn reproducible_build_with_existing_fsh_inputs() {
    let project = fixture("r4");
    let core = core_cache();
    let fsh = project.path().join("input/fsh");
    fs::create_dir(&fsh).unwrap();
    fs::write(fsh.join("demo.fsh"), "Profile: Demo").unwrap();
    let error = run(project.path(), "build", &[], 2);
    assert!(error["error"].as_str().unwrap().contains("--no-sushi"));
    let build = || {
        let result = Command::new(env!("CARGO_BIN_EXE_igpub"))
            .env("SOURCE_DATE_EPOCH", "1700000000")
            .args(["build", "--no-sushi", "--package-cache-folder"])
            .arg(core.path())
            .arg(project.path())
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        fs::read(project.path().join("output/package.tgz")).unwrap()
    };
    assert_eq!(build(), build());
    assert_eq!(
        fs::read_to_string(fsh.join("demo.fsh")).unwrap(),
        "Profile: Demo"
    );
}

#[cfg(unix)]
#[test]
fn refuses_output_symlinks() {
    let project = fixture("r4");
    let other = tempdir().unwrap();
    std::os::unix::fs::symlink(other.path(), project.path().join("output")).unwrap();
    run(project.path(), "build", &[], 2);
    assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);
}

#[test]
fn publication_uses_guide_defaults_without_rewriting_sources() {
    let project = fixture("r4");
    let cache = core_cache();
    let dir = project.path();
    let definition = dir.join("input/resources/StructureDefinition-dated-patient.json");
    edit(definition.clone(), |r| {
        r.as_object_mut().unwrap().remove("version");
        r["publisher"] = json!("Original");
    });
    edit(
        dir.join("input/ImplementationGuide-example.clinic.json"),
        |ig| {
            ig["url"] = json!("http://hl7.org/fhir/test/ImplementationGuide/example.clinic");
            ig["jurisdiction"] =
                json!([{"coding":[{"system":"https://example.org/country","code":"001"}]}]);
            ig["contact"] = json!([{"name":"Clinic","telecom":[{"system":"email","value":"editor@example.org"}]}]);
            ig["definition"]["page"] = json!({"nameUrl":"toc.html","title":"Contents","generation":"html","page":[{"nameUrl":"index.html","title":"Start","generation":"markdown"}]});
            ig["definition"]["parameter"]
                .as_array_mut()
                .unwrap()
                .push(json!({"code":"no-narrative","value":"Patient/*"}));
        },
    );
    edit(dir.join("input/resources/CodeSystem-ward.json"), |r| {
        r["identifier"] = json!([{"use":"old","value":"urn:oid:1.2.3"}])
    });
    edit(dir.join("input/resources/ValueSet-ward.json"), |r| {
        r["identifier"] = json!([{"value":"urn:oid:1.2.4"}])
    });
    fs::write(dir.join("input/ignoreWarnings.txt"),"== Suppressed Messages ==\nWARNING: Patient/both: Patient: Constraint failed: dom-6: missing text\nERROR: CodeSystem/ward: identifier: HL7 terminology resources require an OID.\n").unwrap();
    run(
        dir,
        "build",
        &["--package-cache-folder", cache.path().to_str().unwrap()],
        1,
    );
    let output = dir.join("output");
    let qa = read(output.join("qa.json"));
    assert_eq!(qa["suppressed-warnings"], 1);
    assert_eq!(qa["suppressed"][0]["code"], "dom-6");
    let oid_errors = qa["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["severity"] == "error" && v["code"] == "missing-oid")
        .count();
    assert_eq!(oid_errors, 1);
    assert_eq!(
        read(output.join("package.manifest.json"))["jurisdiction"],
        "https://example.org/country#001"
    );
    let dest = tempdir().unwrap();
    let gz = flate2::read::GzDecoder::new(fs::File::open(output.join("package.tgz")).unwrap());
    tar::Archive::new(gz).unpack(dest.path()).unwrap();
    let package = dest.path().join("package");
    let sd = read(package.join("StructureDefinition-dated-patient.json"));
    assert_eq!(sd["version"], "0.1.0");
    assert_eq!(sd["publisher"], "Original");
    assert!(read(definition).get("version").is_none());
    assert!(
        read(package.join("examples/Patient-both.json"))
            .get("version")
            .is_none()
    );
    assert_eq!(
        read(package.join("package.json"))["maintainers"][0]["email"],
        "editor@example.org"
    );
    let summary = read(package.join("other/validation-summary.json"));
    assert_eq!(summary["CodeSystem/ward"]["errors"], 0);
    assert_eq!(summary["Patient/both"]["warnings"], 1);
    let spec = read(package.join("other/spec.internals"));
    assert!(
        spec["targets"]
            .as_array()
            .unwrap()
            .contains(&json!("index.html"))
    );
    assert_eq!(
        spec["paths"][format!("{}|0.1.0", sd["url"].as_str().unwrap())],
        "StructureDefinition-dated-patient.html"
    );
}

#[test]
fn indexed_package_follows_references_and_rejects_conflicts() {
    let project = fixture("consumer");
    let pkg = tempdir().unwrap();
    let src = Path::new("fixtures/r4/input/resources");
    let mut rows = vec![];
    for name in ["clinic-patient", "dated-patient"] {
        let file = format!("StructureDefinition-{name}.json");
        let data = read(src.join(&file));
        fs::copy(src.join(&file), pkg.path().join(&file)).unwrap();
        rows.push(json!({"resourceType":"StructureDefinition","url":data["url"],"filename":file}));
    }
    rows.push(json!({"resourceType":"StructureDefinition","url":"https://example.org/unreferenced","filename":"unrelated.json"}));
    let index = pkg.path().join(".index.json");
    fs::write(&index, json!({"index-version":2,"files":rows}).to_string()).unwrap();
    fs::write(
        pkg.path().join("package.json"),
        r#"{"name":"example.clinic","version":"0.1.0"}"#,
    )
    .unwrap();
    let args = ["--package-dir", pkg.path().to_str().unwrap()];
    run(project.path(), "check", &args, 0);
    fs::write(pkg.path().join("unrelated.json"), "malformed unused file").unwrap();
    edit(index.clone(), |j| j["index-version"] = json!(1));
    run(project.path(), "check", &args, 0);
    edit(index.clone(), |j| j["files"][2] = j["files"][1].clone());
    let error = run(project.path(), "check", &args, 2);
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("ambiguous profile")
    );
    edit(index, |j| {
        j["files"][2]["filename"] = json!("../escape.json")
    });
    let error = run(project.path(), "check", &args, 2);
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("unsafe index filename")
    );
}

#[test]
fn apply_parameters_override_canonical_metadata_and_check_generated_menu() {
    let project = fixture("r4");
    let cache = core_cache();
    let dir = project.path();
    let sd = dir.join("input/resources/StructureDefinition-dated-patient.json");
    edit(sd.clone(), |r| {
        r["version"] = json!("4.0.1");
        r["publisher"] = json!("Previous");
    });
    edit(
        dir.join("input/ImplementationGuide-example.clinic.json"),
        |ig| {
            let params = ig["definition"]["parameter"].as_array_mut().unwrap();
            for field in ["publisher", "version"] {
                params.push(json!({"code":format!("apply-{field}"),"value":"true"}));
            }
        },
    );
    let includes = dir.join("fsh-generated/includes");
    fs::create_dir_all(&includes).unwrap();
    fs::write(
        includes.join("menu.xml"),
        r##"<ul><a href="#" data-toggle="dropdown">Menu</a></ul>"##,
    )
    .unwrap();
    run(
        dir,
        "build",
        &["--package-cache-folder", cache.path().to_str().unwrap()],
        1,
    );
    let dest = tempdir().unwrap();
    let gz = flate2::read::GzDecoder::new(fs::File::open(dir.join("output/package.tgz")).unwrap());
    tar::Archive::new(gz).unpack(dest.path()).unwrap();
    let packaged = read(
        dest.path()
            .join("package/StructureDefinition-dated-patient.json"),
    );
    assert_eq!(packaged["version"], "0.1.0");
    assert_eq!(packaged["publisher"], "Example Clinic");
    assert_eq!(read(sd)["version"], "4.0.1");
    let qa = read(dir.join("output/qa.json"));
    assert!(
        qa["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["code"] == "menu-dropdown" && i["severity"] == "error")
    );
}

#[test]
fn maki_site_uses_inherited_layouts_and_cleans_owned_files() {
    let guide = fixture("r4");
    let cache = core_cache();
    let root = guide.path();
    let out = root.join("output");
    let ini = root.join("ig.ini");
    fs::write(
        &ini,
        fs::read_to_string(&ini)
            .unwrap()
            .replace("fhir2.base.template#1.1.1", "hl7.fhir.template#2.2.0"),
    )
    .unwrap();
    let mut prior = None;
    for id in [
        "fhir2.base.template#1.1.1",
        "hl7.base.template#2.2.0",
        "hl7.fhir.template#2.2.0",
    ] {
        let (name, ver) = id.split_once('#').unwrap();
        let dir = cache.path().join(id);
        fs::create_dir_all(dir.join("package")).unwrap();
        fs::create_dir_all(dir.join("includes")).unwrap();
        let mut meta = json!({"name":name,"version":ver,"type":"fhir.template"});
        if let Some((parent, version)) = prior {
            meta["base"] = json!(parent);
            meta["dependencies"][parent] = json!(version);
            fs::write(dir.join("includes/_append.header.html"), name).unwrap();
        }
        fs::write(dir.join("package/package.json"), meta.to_string()).unwrap();
        prior = Some((name, ver));
    }
    let base = cache.path().join("fhir2.base.template#1.1.1");
    let config = json!({"defaults":{"Any":{"template-base":"template/layouts/basic.html","base":"{{[type]}}-{{[id]}}.html"},"ImplementationGuide:base":{"template-base":""}}});
    for (name,data) in [
      ("config.json",config.to_string()),
      ("translations/stringsBase.json","{}".into()),
      ("translations/stringsArtifacts.json","{}".into()),
      ("includes/header.html","{% include en/menu.xml %}".into()),
      ("includes/template-page.html","{{page.name}}".into()),
      ("includes/template-page-md.html","{% include header.html %}{% capture body %}{% include index.md %}{% endcapture %}{{body | markdownify}}".into()),
      ("layouts/basic.html","<html><title>{{[id]}}</title><a href=\"index.html\">Home</a></html>".into()),
      ("content/searchform.html","<title>Search</title>".into()),
      ("content/assets/js/artifacts-table-data.js","var rows = {{site.data.artifactsTable | jsonify}}".into()),
    ]{
        let target=base.join(name);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target,data).unwrap();
    }
    let cache_path = cache.path().to_str().unwrap();
    run(root, "-ig", &["-package-cache-folder", cache_path], 0);
    let home = fs::read_to_string(out.join("en/index.html")).unwrap();
    assert!(home.contains("hl7.base.templatehl7.fhir.template"));
    assert!(home.contains("<p>The clinic requires"));
    assert!(out.join("en/Patient-valid.html").is_file());
    assert!(out.join("full-ig.zip").is_file());
    assert_eq!(read(out.join("qa.json"))["broken-links"], 0);
    fs::write(out.join("en/custom.html"), "owned by user").unwrap();
    run(
        root,
        "-ig",
        &["-generation-off", "-package-cache-folder", cache_path],
        0,
    );
    assert!(!out.join("en/Patient-valid.html").exists());
    assert!(out.join("en/custom.html").is_file());
    fs::write(out.join("index.html"), "unmanaged").unwrap();
    run(root, "-ig", &["-package-cache-folder", cache_path], 2);
    assert_eq!(
        fs::read_to_string(out.join("index.html")).unwrap(),
        "unmanaged"
    );
}
