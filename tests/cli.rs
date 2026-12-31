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
    copy_tree(&Path::new("fixtures").join(name), t.path());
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
fn never_claims_a_java_build_succeeded() {
    let output = Command::new(env!("CARGO_BIN_EXE_igpub"))
        .args(["-ig", "fixtures/r4", "-generation-off"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
}
