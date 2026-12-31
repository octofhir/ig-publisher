//! Offline FHIR R4 guide discovery, validation and packaging.
mod build;
mod canonical;
mod messages;
mod narrative;
mod package;
mod project;
mod publication;
mod qa;
mod site;
mod snapshot;
mod terminology;
mod validation;

pub use build::{build, build_with_site};

use anyhow::{Result, ensure};
use serde::Serialize;
use std::{
    fmt,
    path::{Path, PathBuf},
};

#[derive(Serialize, Debug)]
pub struct Report {
    pub guide: String,
    pub template: String,
    pub package_id: Option<String>,
    pub fhir_version: Option<String>,
    pub dependencies: Vec<String>,
    pub fsh: bool,
    pub resources: usize,
    pub checked: usize,
    pub scope: &'static str,
    pub issues: Vec<Issue>,
}

#[derive(Serialize, Debug, PartialEq, Eq, Ord, PartialOrd)]
pub struct Issue {
    pub file: String,
    pub severity: &'static str,
    pub code: String,
    pub path: String,
    pub message: String,
}
impl Report {
    pub fn count(&self, severity: &str) -> usize {
        self.issues
            .iter()
            .filter(|i| i.severity == severity)
            .count()
    }
    pub fn error_count(&self) -> usize {
        self.count("error")
    }
    fn error(&mut self, file: &str, code: &str, message: impl Into<String>) {
        self.issues.push(Issue {
            file: file.into(),
            severity: "error",
            code: code.into(),
            path: String::new(),
            message: message.into(),
        })
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "{} · FHIR {} · {}",
            self.package_id.as_deref().unwrap_or("?"),
            self.fhir_version.as_deref().unwrap_or("?"),
            self.template
        )?;
        writeln!(
            f,
            "Guide: {}  |  FSH: {}  |  Resources: {}",
            self.guide, self.fsh, self.resources
        )?;
        for dep in &self.dependencies {
            writeln!(f, "Dependency: {dep}")?;
        }
        for i in &self.issues {
            writeln!(
                f,
                "{} [{}] {} {} {}",
                i.severity, i.code, i.file, i.path, i.message
            )?;
        }
        writeln!(
            f,
            "{} · {} checked, {} errors, {} warnings, {} hints",
            self.scope,
            self.checked,
            self.error_count(),
            self.count("warning"),
            self.count("information")
        )
    }
}

pub fn inspect(path: &Path) -> Result<Report> {
    let mut report = project::Project::load(path)?.report;
    report.issues.sort();
    Ok(report)
}

pub async fn check(path: &Path, packages: &[PathBuf]) -> Result<Report> {
    let mut project = project::Project::load(path)?;
    ensure!(
        project.report.fhir_version.as_deref() == Some("4.0.1"),
        "check requires FHIR R4 (4.0.1)"
    );
    project.report.scope = "R4 JSON examples (offline, no templates or external TX)";
    if project.report.error_count() == 0 {
        let deps = validation::load_dependencies(packages, &project, None)?;
        validation::run(&mut project, &deps, false).await?;
    }
    project.report.issues.sort();
    Ok(project.report)
}
