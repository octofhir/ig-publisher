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
fn rejects_site_generation() {
    let output = Command::new(env!("CARGO_BIN_EXE_igpub"))
        .args(["-ig", "fixtures/r4"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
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
    assert_eq!(outcomes["entry"].as_array().unwrap().len(), 5);
    assert_eq!(qa["warnings"], 3);
    assert_eq!(summary["StructureDefinition/dated-patient"]["warnings"], 1);
    assert_eq!(summary["StructureDefinition/clinic-patient"]["warnings"], 0);
    assert_eq!(summary["ValueSet/ward"]["warnings"], 1);
    assert_eq!(summary["CodeSystem/ward"]["warnings"], 1);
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
