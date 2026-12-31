//! Use core R4 snapshot order, choice types and primitive metadata for the
//! downloadable representations. The JSON used by the package stays intact.
use super::*;
use std::fmt::Write;

#[derive(Clone)]
struct Field {
    key: String,
    path: String,
    ty: String,
    owner: String,
}
pub(super) struct Model {
    dir: PathBuf,
    loaded: BTreeSet<String>,
    children: BTreeMap<String, Vec<Field>>,
}
impl Model {
    pub fn new(cache: &Path) -> Self {
        Self {
            dir: cache.join("hl7.fhir.r4.core#4.0.1/package"),
            loaded: BTreeSet::new(),
            children: BTreeMap::new(),
        }
    }
    fn load(&mut self, name: &str) -> Result<()> {
        let kind = name.split('.').next().unwrap_or_default();
        if !safe(kind) || !self.loaded.insert(kind.into()) {
            return Ok(());
        }
        let file = self.dir.join(format!("StructureDefinition-{kind}.json"));
        if !file.is_file() {
            return Ok(());
        }
        let def = read_json(&file)?;
        for e in rows(&def["snapshot"]["element"]) {
            let Some((parent, leaf)) = s(&e["path"]).rsplit_once('.') else {
                continue;
            };
            let owner = s(&e["base"]["path"])
                .rsplit_once('.')
                .map_or(parent, |x| x.0);
            let mut add = |key: String, ty: &str| {
                let next = if let Some(reference) = s(&e["contentReference"]).strip_prefix('#') {
                    reference
                } else if matches!(ty, "BackboneElement" | "Element" | "") {
                    s(&e["path"])
                } else {
                    ty
                };
                self.children.entry(parent.into()).or_default().push(Field {
                    key,
                    path: next.into(),
                    ty: ty.into(),
                    owner: owner.into(),
                });
            };
            if let Some(stem) = leaf.strip_suffix("[x]") {
                for t in rows(&e["type"]) {
                    let ty = s(&t["code"]);
                    if let Some(first) = ty.chars().next() {
                        add(
                            format!(
                                "{stem}{}{}",
                                first.to_ascii_uppercase(),
                                &ty[first.len_utf8()..]
                            ),
                            ty,
                        );
                    }
                }
            } else {
                add(leaf.into(), s(&e["type"][0]["code"]));
            }
        }
        Ok(())
    }
    fn fields(&mut self, obj: &Value, path: &str) -> Result<Vec<Field>> {
        self.load(path)?;
        let mut result = Vec::new();
        let mut seen = BTreeSet::new();
        for f in self.children.get(path).into_iter().flatten() {
            if (obj.get(&f.key).is_some() || obj.get(format!("_{}", f.key)).is_some())
                && seen.insert(f.key.clone())
            {
                result.push(f.clone());
            }
        }
        for key in obj.as_object().into_iter().flat_map(|m| m.keys()) {
            let key = key.trim_start_matches('_');
            ensure!(safe(key), "invalid FHIR field {key}");
            if key != "resourceType" && seen.insert(key.to_string()) {
                result.push(Field {
                    key: key.into(),
                    path: format!("{path}.{key}"),
                    ty: String::new(),
                    owner: path.into(),
                });
            }
        }
        Ok(result)
    }
    pub fn serialize(&mut self, v: &Value, fmt: &str, canonical: &str) -> Result<String> {
        if fmt == "json" {
            return Ok(serde_json::to_string_pretty(v)?);
        }
        let kind = s(&v["resourceType"]);
        if fmt == "xml" {
            let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
            self.xml(&mut out, kind, kind, v, &Value::Null)?;
            Ok(out)
        } else {
            let id = s(&v["id"]);
            let url = url::Url::parse(&format!("{canonical}/{kind}/{id}"))?;
            let mut out = format!(
                "@prefix fhir: <http://hl7.org/fhir/> .\n@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\n<{url}> a fhir:{kind} ;\n  fhir:nodeRole fhir:treeRoot"
            );
            self.rdf(&mut out, v, kind, 1)?;
            out.push_str(" .\n");
            Ok(out)
        }
    }
    fn xml(
        &mut self,
        out: &mut String,
        tag: &str,
        path: &str,
        v: &Value,
        meta: &Value,
    ) -> Result<()> {
        ensure!(safe(tag), "invalid XML element");
        let resource = v["resourceType"].is_string();
        let element = if v.is_object() { v } else { meta };
        write!(out, "<{tag}")?;
        if resource {
            out.push_str(" xmlns=\"http://hl7.org/fhir\"");
        } else if let Some(id) = element["id"].as_str() {
            write!(out, " id=\"{}\"", esc(id))?;
        }
        if path == "Extension" && element["url"].is_string() {
            write!(out, " url=\"{}\"", esc(s(&element["url"])))?;
        }
        if !v.is_object() && !v.is_null() {
            let value = scalar(v);
            write!(
                out,
                " value=\"{}\"",
                esc(&value)
                    .replace('\n', "&#10;")
                    .replace('\r', "&#13;")
                    .replace('\t', "&#9;")
            )?;
        }
        if !element.is_object() {
            out.push_str("/>");
            return Ok(());
        }
        out.push('>');
        for f in self.fields(element, if v.is_object() { path } else { "Element" })? {
            if (f.key == "id" && !resource) || (f.key == "url" && path == "Extension") {
                continue;
            }
            for (item, m) in values(element, &f.key) {
                if f.key == "div" && path == "Narrative" {
                    out.push_str(s(item))
                } else if let Some(kind) = item["resourceType"].as_str() {
                    write!(out, "<{}>", f.key)?;
                    self.xml(out, kind, kind, item, &Value::Null)?;
                    write!(out, "</{}>", f.key)?;
                } else {
                    self.xml(out, &f.key, &f.path, item, m)?;
                }
            }
        }
        write!(out, "</{tag}>")?;
        Ok(())
    }
    fn rdf(&mut self, out: &mut String, v: &Value, path: &str, depth: usize) -> Result<()> {
        for f in self.fields(v, path)? {
            for (i, (item, meta)) in values(v, &f.key).into_iter().enumerate() {
                write!(
                    out,
                    " ;\n{}fhir:{}.{} [",
                    "  ".repeat(depth),
                    f.owner,
                    f.key
                )?;
                let offset = out.len();
                if let Some(kind) = item["resourceType"].as_str() {
                    ensure!(safe(kind), "invalid resource type");
                    write!(out, " a fhir:{kind}")?;
                    self.rdf(out, item, kind, depth + 1)?;
                } else if item.is_object() {
                    self.rdf(out, item, &f.path, depth + 1)?;
                } else {
                    let dt = match f.ty.as_str() {
                        "boolean" | "integer" | "decimal" | "dateTime" | "time" | "positiveInt"
                        | "unsignedInt" | "date"
                            if scalar(item).len() != 4 || f.ty != "date" =>
                        {
                            format!("^^xsd:{}", f.ty)
                        }
                        "instant" => "^^xsd:dateTime".to_string(),
                        _ => String::new(),
                    };
                    if !item.is_null() {
                        write!(out, " fhir:value {}{dt}", json!(scalar(item)))?;
                    }
                    if meta.is_object() {
                        self.rdf(out, meta, "Element", depth + 1)?;
                    }
                }
                if out[offset..].starts_with(" ;") {
                    out.remove(offset + 1);
                }
                if v[&f.key].is_array() {
                    if out.len() > offset {
                        out.push_str(" ;");
                    }
                    write!(out, " fhir:index {i}")?;
                }
                out.push_str(" ]");
            }
        }
        Ok(())
    }
}
fn scalar(v: &Value) -> String {
    v.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| v.to_string())
}
fn values<'a>(obj: &'a Value, key: &str) -> Vec<(&'a Value, &'a Value)> {
    let v = &obj[key];
    let m = &obj[format!("_{key}")];
    if v.is_array() || m.is_array() {
        let n = rows(v).count().max(rows(m).count());
        (0..n).map(|i| (&v[i], &m[i])).collect()
    } else {
        vec![(v, m)]
    }
}
