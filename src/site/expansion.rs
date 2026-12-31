//! Offline expansion for explicit code lists, whole complete code systems
//! and imports of complete pre-expanded ValueSets.
use super::*;
type Index = BTreeMap<String, Value>;
type Codes = BTreeMap<(String, String), Value>;

#[derive(Debug)]
pub(super) enum Failure {
    Missing(String),
    Server(String),
}
use Failure::*;

fn add(codes: &mut Codes, system: &str, c: &Value) {
    let code = s(&c["code"]);
    if code.is_empty() {
        return;
    }
    let mut entry = json!({"system":system,"code":code});
    if let Some(display) = c.get("display") {
        entry["display"] = display.clone();
    }
    codes.insert((system.to_owned(), code.to_owned()), entry);
}
fn concepts(codes: &mut Codes, system: &str, v: &Value) {
    for c in rows(&v["concept"]) {
        add(codes, system, c);
        concepts(codes, system, c);
    }
}

pub(super) fn expand(
    v: &Value,
    systems: &Index,
    imports: &Index,
    versions: &Parts,
) -> std::result::Result<Vec<Value>, Failure> {
    let mut result = Codes::new();
    for action in ["include", "exclude"] {
        for inc in rows(&v["compose"][action]) {
            let mut set = Codes::new();
            let system = s(&inc["system"]);
            if !system.is_empty() {
                let version = inc["version"]
                    .as_str()
                    .or_else(|| versions.get(system).map(String::as_str));
                let Some(cs) = systems
                    .get(system)
                    .filter(|cs| version.is_none_or(|v| cs["version"] == v))
                else {
                    return Err(Missing(format!("{system} {}", version.unwrap_or_default())));
                };
                if cs["content"] != "complete" || inc["filter"].is_array() {
                    return Err(Server(system.into()));
                }
                concepts(&mut set, system, cs);
                if inc["concept"].is_array() {
                    let mut selected = Codes::new();
                    for item in rows(&inc["concept"]) {
                        let code = s(&item["code"]);
                        let Some(known) = set.get(&(system.into(), code.into())) else {
                            return Err(Missing(format!("{system}#{code}")));
                        };
                        add(
                            &mut selected,
                            system,
                            if item["display"].is_string() {
                                item
                            } else {
                                known
                            },
                        );
                    }
                    set = selected;
                }
            }
            for (i, url) in rows(&inc["valueSet"]).enumerate() {
                let key = s(url);
                let (base, version) = key
                    .split_once('|')
                    .map_or((key, None), |(u, v)| (u, Some(v)));
                let Some(import) = imports
                    .get(base)
                    .filter(|x| version.is_none_or(|v| x["version"] == v))
                else {
                    return Err(Missing(key.into()));
                };
                let exp = &import["expansion"];
                let mut codes = Codes::new();
                if !exp["contains"].is_array() || exp["offset"].as_u64().unwrap_or(0) > 0 {
                    return Err(Server(key.into()));
                }
                for item in rows(&exp["contains"]) {
                    if item["contains"].is_array() || !item["system"].is_string() {
                        return Err(Server(key.into()));
                    }
                    add(&mut codes, s(&item["system"]), item);
                }
                if exp["total"]
                    .as_u64()
                    .is_some_and(|n| n != codes.len() as u64)
                {
                    return Err(Server(key.into()));
                }
                if i == 0 && system.is_empty() {
                    set = codes;
                } else {
                    set.retain(|k, _| codes.contains_key(k));
                }
            }
            if action == "include" {
                result.extend(set);
            } else {
                result.retain(|k, _| !set.contains_key(k));
            }
        }
    }
    Ok(result.into_values().collect())
}

pub(super) fn write(
    out: &Path,
    model: &mut formats::Model,
    jobs: &[Job],
    expanded: &Index,
    now: DateTime<Utc>,
    canonical: &str,
) -> Result<()> {
    use std::io::Write;
    let mut entries = Vec::new();
    for job in jobs {
        let v = job.v;
        if v["resourceType"] != "ValueSet" {
            continue;
        }
        let Some(exp) = v.get("expansion").or_else(|| expanded.get(s(&v["url"]))) else {
            continue;
        };
        let mut resource = v.clone();
        let fields = resource.as_object_mut().unwrap();
        for k in ["id", "text", "compose"] {
            fields.remove(k);
        }
        resource["expansion"] = exp.clone();
        entries.push(json!({"fullUrl":v["url"],"resource":resource}));
    }
    if entries.is_empty() {
        return Ok(());
    }
    let bundle = json!({"resourceType":"Bundle","type":"collection","timestamp":now.to_rfc3339(),"entry":entries});
    for fmt in ["json", "xml"] {
        let name = format!("expansions.{fmt}");
        let body = model.serialize(&bundle, fmt, canonical)?;
        fs::write(out.join(&name), &body)?;
        let mut archive = zip::ZipWriter::new(fs::File::create(out.join(format!("{name}.zip")))?);
        archive.start_file(name, zip::write::SimpleFileOptions::default())?;
        archive.write_all(body.as_bytes())?;
        archive.finish()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imported_exclusions_and_partial_expansions() {
        let v = json!({"compose":{"include":[{"system":"urn:s"}],"exclude":[{"valueSet":["urn:remove"]}]}});
        let systems = Index::from([(
            "urn:s".into(),
            json!({"content":"complete","concept":[{"code":"a","concept":[{"code":"b"}]}]}),
        )]);
        let mut imports = Index::from([(
            "urn:remove".into(),
            json!({"expansion":{"contains":[{"system":"urn:s","code":"b"}]}}),
        )]);
        let got = expand(&v, &systems, &imports, &Parts::new()).unwrap();
        assert_eq!(got, vec![json!({"system":"urn:s","code":"a"})]);
        imports.get_mut("urn:remove").unwrap()["expansion"]["total"] = json!(2);
        assert!(expand(&v, &systems, &imports, &Parts::new()).is_err());
    }
}
