//! Select display rows without changing the published snapshot.
use super::*;
use std::fmt::Write;

pub(super) struct View<'a> {
    pub elements: Vec<(&'a Value, String, Option<&'a Value>)>,
    pub implicit: BTreeSet<String>,
}

fn typed(id: &str) -> String {
    id.split('.')
        .map(|part| part.split_once("[x]:").map_or(part, |(_, t)| t))
        .collect::<Vec<_>>()
        .join(".")
}

fn parents(set: &mut BTreeSet<String>, mut id: &str) {
    loop {
        set.insert(id.to_owned());
        let Some((parent, _)) = id.rsplit_once('.') else {
            break;
        };
        id = parent;
    }
}

pub(super) fn view<'a>(sd: &'a Value, scope: &str) -> View<'a> {
    let snapshot = &sd["snapshot"]["element"];
    let mut explicit = BTreeMap::new();
    let mut needed = BTreeSet::new();
    let mut implicit = BTreeSet::new();
    let mut choices = BTreeSet::new();
    for e in rows(&sd["differential"]["element"]) {
        let id = s(&e["id"]);
        explicit.insert(id, e);
        parents(&mut needed, id);
    }
    for e in rows(snapshot) {
        let id = s(&e["id"]);
        if let Some((head, _)) = id.split_once("[x]:")
            && (needed.contains(&typed(id)) || needed.contains(id))
        {
            choices.insert(head);
        }
    }
    if scope == "snapshot-by-key" {
        for e in rows(snapshot) {
            let id = s(&e["id"]);
            if e["mustSupport"] == true || (e["type"][0]["code"] == "Narrative" && e["max"] != "0")
            {
                parents(&mut needed, id);
            }
        }
    }
    if scope == "snapshot-by-key" {
        for e in rows(snapshot) {
            if let Some((head, tail)) = s(&e["id"]).rsplit_once(':')
                && !tail.contains('.')
                && !needed.contains(head)
            {
                implicit.insert(head.to_owned());
            }
        }
    }
    for id in &needed {
        if let Some((head, tail)) = id.rsplit_once(':')
            && !tail.contains('.')
            && !needed.contains(head)
        {
            implicit.insert(head.to_string());
        }
    }
    let mut included = BTreeSet::new();
    let mut elements = Vec::new();
    for e in rows(snapshot) {
        let id = s(&e["id"]);
        let path = s(&e["path"]);
        let alias = typed(id);
        let change = explicit
            .get(id)
            .or_else(|| explicit.get(alias.as_str()))
            .copied();
        let requested = needed.contains(id) || needed.contains(&alias) || implicit.contains(id);
        let label = match scope {
            "diff" => {
                if !requested {
                    continue;
                }
                if needed.contains(&alias) {
                    alias
                } else {
                    id.to_owned()
                }
            }
            _ => {
                // Snapshot expansion may synthesize one sibling for each base
                // choice. Only the constrained choices belong to a closed slice.
                if let Some((head, tail)) = id.split_once("[x]:")
                    && choices.contains(head)
                    && !tail.contains('.')
                    && change.is_none()
                    && !explicit.keys().any(|key| {
                        key.starts_with(&format!("{alias}.")) || key.starts_with(&format!("{id}."))
                    })
                {
                    continue;
                }
                if scope == "snapshot-by-key"
                    && let Some((parent, _)) = id.rsplit_once('.')
                {
                    if !included.contains(parent) {
                        continue;
                    }
                    let modifier = e["isModifier"] == true;
                    let sliced = e["slicing"].is_object()
                        && !path.ends_with(".extension")
                        && !path.ends_with(".modifierExtension");
                    let constrained = (e["binding"]["strength"] == "extensible"
                        && e["binding"]["valueSet"].as_str().is_some_and(|v| {
                            v.starts_with("http://hl7.org/fhir/ValueSet/") && !v.contains('|')
                        }))
                        || e["min"] != 0
                        || e["min"] != e["base"]["min"]
                        || e["max"] != e["base"]["max"]
                        || rows(&e["condition"]).count() > 1
                        || e.as_object().is_some_and(|obj| {
                            obj.keys().any(|k| {
                                k.starts_with("fixed")
                                    || k.starts_with("pattern")
                                    || k.starts_with("minValue")
                                    || k.starts_with("maxValue")
                            })
                        });
                    let inherited = needed.contains(path);
                    if !(requested
                        || inherited
                        || modifier
                        || sliced
                        || constrained
                        || e["sliceName"].is_string())
                    {
                        continue;
                    }
                }
                id.to_owned()
            }
        };
        included.insert(id);
        elements.push((e, label, change));
    }
    View { elements, implicit }
}

pub(super) fn details(e: &Value) -> String {
    let mut out = String::new();
    for (field, label) in [
        ("requirements", "Requirements"),
        ("meaningWhenMissing", "Meaning if missing"),
        ("isModifierReason", "Modifier reason"),
        ("contentReference", "Content reference"),
        ("sliceName", "Slice name"),
    ] {
        if let Some(value) = e[field].as_str() {
            let _ = write!(out, "<p><b>{label}</b> {}</p>", esc(value));
        }
    }
    if let Some(n) = e["maxLength"].as_u64() {
        let _ = write!(out, "<p><b>Maximum length</b> {n}</p>");
    }
    for (field, label) in [("alias", "Aliases"), ("condition", "Conditions")] {
        let values = rows(&e[field]).map(|x| esc(s(x))).collect::<Vec<_>>();
        if !values.is_empty() {
            let _ = write!(out, "<p><b>{label}</b> {}</p>", values.join(", "));
        }
    }
    for rule in rows(&e["constraint"]) {
        let _ = write!(
            out,
            "<p><b>{}</b> ({}) {}<br/><code>{}</code></p>",
            esc(s(&rule["key"])),
            esc(grade(rule)),
            esc(s(&rule["human"])),
            esc(s(&rule["expression"]))
        );
    }
    out
}

pub(super) fn slicing(e: &Value) -> String {
    let slice = &e["slicing"];
    if !slice.is_object() {
        return String::new();
    }
    let on = rows(&slice["discriminator"])
        .map(|x| format!("{}:{}", esc(s(&x["type"])), esc(s(&x["path"]))))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "<br/><b>Slice:</b> {}, {} by {on}",
        if slice["ordered"] == true {
            "Ordered"
        } else {
            "Unordered"
        },
        match s(&slice["rules"]) {
            "closed" => "Closed",
            "openAtEnd" => "OpenAtEnd",
            _ => "Open",
        }
    )
}

pub(super) fn aliases(e: &Value) -> BTreeSet<String> {
    let id = s(&e["id"]);
    let mut result = BTreeSet::new();
    if id.contains("[x]:") {
        result.insert(typed(id));
        let mut it = id.split('.').map(|p| {
            p.split_once("[x]:")
                .map(|(_, t)| format!("{t}:{t}"))
                .unwrap_or_else(|| p.to_owned())
        });
        result.insert(it.by_ref().collect::<Vec<_>>().join("."));
    } else if id.ends_with("[x]") {
        let prefix = id.trim_end_matches("[x]");
        for t in rows(&e["type"]) {
            let name = s(&t["code"]);
            let Some(first) = name.chars().next() else {
                continue;
            };
            let variant = format!(
                "{prefix}{}{}",
                first.to_uppercase(),
                &name[first.len_utf8()..]
            );
            let tail = variant.rsplit('.').next().unwrap();
            result.extend([
                variant.clone(),
                format!("{variant}:{tail}"),
                format!("{id}:{tail}"),
            ]);
        }
    }
    result
}

pub(super) fn grade(rule: &Value) -> &str {
    if rows(&rule["extension"]).any(|x| {
        x["url"] == "http://hl7.org/fhir/StructureDefinition/elementdefinition-bestpractice"
            && x["valueBoolean"] == true
    }) {
        "best practice"
    } else {
        s(&rule["severity"])
    }
}

// Inherited Markdown links resolve relative to the R4 specification.
pub(super) fn binding_description(binding: &Value) -> String {
    let mut result = maki_site::markdown(s(&binding["description"]));
    for stem in ["valueset-", "codesystem-"] {
        result = result.replace(
            &format!("href=\"{stem}"),
            &format!("href=\"http://hl7.org/fhir/R4/{stem}"),
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_choice_resolves_to_constrained_slice_only() {
        let sd = json!({
        "differential":{"element":[{"id":"Observation.valueQuantity","min":1}]},
        "snapshot":{"element":[
            {"id":"Observation"},
            {"id":"Observation.value[x]","slicing":{"rules":"closed"}},
            {"id":"Observation.value[x]:valueQuantity","sliceName":"valueQuantity","min":1},
            {"id":"Observation.value[x]:valueString","sliceName":"valueString","min":0}
        ]}});
        let d = view(&sd, "diff");
        assert_eq!(
            d.elements
                .iter()
                .map(|(_, id, _)| id.as_str())
                .collect::<Vec<_>>(),
            ["Observation", "Observation.valueQuantity"]
        );
        assert_eq!(d.elements[1].2.unwrap()["min"], 1);
        assert!(aliases(d.elements[1].0).contains("Observation.valueQuantity"));
        assert_eq!(view(&sd, "snapshot").elements.len(), 3);
        assert_eq!(rows(&sd["snapshot"]["element"]).count(), 4);
    }

    #[test]
    fn key_includes_ancestors_and_modifiers() {
        let sd = json!({"snapshot":{"element":[
            {"id":"Patient"},
            {"id":"Patient.name","min":0,"max":"*","base":{"min":0,"max":"*"}},
            {"id":"Patient.name.given","mustSupport":true},
            {"id":"Patient.active","isModifier":true},
            {"id":"Patient.photo","min":0,"max":"*","base":{"min":0,"max":"*"}}
        ]}});
        let k = view(&sd, "snapshot-by-key");
        assert_eq!(k.elements.len(), 4);
        assert_eq!(k.elements[3].1, "Patient.active");
    }

    #[test]
    fn best_practice_is_a_display_grade() {
        let rule = json!({"severity":"error","extension":[{"url":"http://hl7.org/fhir/StructureDefinition/elementdefinition-bestpractice","valueBoolean":true}]});
        assert_eq!(grade(&rule), "best practice");
        assert_eq!(rule["severity"], "error");
    }
}
