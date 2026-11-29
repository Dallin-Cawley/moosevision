//! Raw model output → labels (port of `sorting/labeler.py`), plus the label-store fingerprint.
//!
//! | Tier | Rule |
//! |---|---|
//! | 1 animal? | any `animal` or `person` box ≥ animal_threshold (tiny boxes count but name nothing) |
//! | 2 moose?  | an animal box whose top species is moose |
//! | 3 others  | `person` box ≥ human_threshold → human; top species deer/elk/cougar/turkey with p ≥ other_min_confidence |
//! | canids    | top species dog/coyote/fox/wolf: `dog` only when p(dog) > dog_min_confidence, else `wild_canid`, |
//! |           | when the canids together reach other_min_confidence |
//!
//! Species in `ignore_species` can't be a box's top species. Thresholds still use the raw
//! probabilities, so ignoring species never makes another animal look more certain.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::config::LabelArgs;
use crate::models::Manifest;
use crate::rules::{DOG, MOOSE, PhotoLabels, WILD_CANID, ordered};

/// The classifier's first candidates (their order is part of the label-store fingerprint: don't reorder).
pub const SPECIES_ANIMALS: [&str; 5] = ["moose", "deer", "elk", "cougar", "dog"];
/// Top species that name the label of the same name.
const NAMED_SPECIES: [&str; 4] = ["deer", "elk", "cougar", "turkey"];
/// Non-domestic canids: all labelled `wild_canid`.
pub const WILD_CANIDS: [&str; 4] = ["coyote", "fox", "red fox", "gray wolf"];

fn is_canid(species: &str) -> bool {
    species == DOG || WILD_CANIDS.contains(&species)
}

pub fn species_candidates(distractors: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in SPECIES_ANIMALS.iter().map(|s| s.to_string()).chain(distractors.iter().map(|d| d.trim().to_lowercase())) {
        if !c.is_empty() && !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

pub fn model_name(manifest: &Manifest) -> String {
    format!("onnx:{}+onnx:{}", manifest.megadetector.version, manifest.bioclip.model)
}

/// Must equal Python's `labeler.fingerprint()` so both tools reuse each other's cached results:
/// sha256(json.dumps(key, sort_keys=True))[:12].
pub fn fingerprint(manifest: &Manifest, args: &LabelArgs) -> String {
    let candidates = species_candidates(&args.distractors);
    let mut taxonomy = Map::new();
    for c in &candidates {
        let subject = manifest.bioclip.prompts.get(c).filter(|s| *s != c);
        taxonomy.insert(c.clone(), subject.map_or(Value::Null, |s| Value::String(s.clone())));
    }
    let key = json!({
        "detector": ["onnx", model_name(manifest), args.detection_threshold],
        "species": [manifest.bioclip.model, manifest.bioclip.prompt_templates, candidates, Value::Object(taxonomy)],
        "image": args.info_bar_fraction,
        "pad": args.crop_pad,
    });
    let digest = Sha256::digest(py_json(&key).as_bytes());
    hex::encode(digest)[..12].to_string()
}

/// `json.dumps(value, sort_keys=True)` with Python's default separators and float formatting.
pub fn py_json(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() => py_float(f),
            _ => n.to_string(),
        },
        Value::String(s) => py_str(s),
        Value::Array(a) => format!("[{}]", a.iter().map(py_json).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => {
            let sorted: BTreeMap<&String, &Value> = o.iter().collect();
            let items: Vec<String> = sorted.into_iter().map(|(k, v)| format!("{}: {}", py_str(k), py_json(v))).collect();
            format!("{{{}}}", items.join(", "))
        }
    }
}

fn py_float(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e16 { format!("{f:.1}") } else { format!("{f}") }
}

fn py_str(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Drop ignored species (Python: `_without`). Their probability isn't handed to the others:
/// an ignored species just can't be the top one, and every threshold still sees the raw scores.
/// Order is kept, so the first maximum is the same one Python's `max()` finds.
fn without<'a>(species: Vec<(&'a str, f64)>, ignore: &[String]) -> Vec<(&'a str, f64)> {
    species.into_iter().filter(|(n, _)| !ignore.iter().any(|i| !i.trim().is_empty() && i.trim().eq_ignore_ascii_case(n))).collect()
}

/// Labels from the stored raw detections (`{"detections": [...]}`, as written by either tool).
pub fn labels_from_raw(path: &Path, raw: &Value, a: &LabelArgs, cached: bool) -> PhotoLabels {
    let mut animal_sure = false;
    let mut distractor = false;
    let mut confirmed: BTreeSet<&str> = BTreeSet::new();
    let mut unsettled: BTreeSet<&str> = BTreeSet::new();
    let (mut p_animal, mut p_human) = (0.0f64, 0.0f64);
    let mut p_species: Map<String, Value> = Map::new();

    let empty = Vec::new();
    for det in raw.get("detections").and_then(Value::as_array).unwrap_or(&empty) {
        let label = det.get("label").and_then(Value::as_str).unwrap_or("");
        let conf = det.get("confidence").and_then(Value::as_f64).unwrap_or(0.0);
        if label == "person" {
            p_human = p_human.max(conf);
            if conf >= a.animal_threshold {
                animal_sure = true;
            }
            if conf >= a.human_threshold {
                confirmed.insert("human");
            } else if conf >= a.unsettled_min {
                unsettled.insert("human");
            }
            continue;
        }
        if label != "animal" {
            continue; // vehicles never count
        }
        p_animal = p_animal.max(conf);
        let species: Vec<(&str, f64)> = det
            .get("species")
            .and_then(Value::as_object)
            .map(|o| o.iter().map(|(k, v)| (k.as_str(), v.as_f64().unwrap_or(0.0))).collect())
            .unwrap_or_default();
        for (name, p) in &species {
            let prev = p_species.get(*name).and_then(Value::as_f64).unwrap_or(0.0);
            p_species.insert(name.to_string(), json!(prev.max(*p)));
        }
        if conf < a.animal_threshold {
            continue;
        }
        animal_sure = true;
        let b: Vec<f64> = det.get("box").and_then(Value::as_array).map(|v| v.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
        let small = b.len() == 4 && (b[2] - b[0]).min(b[3] - b[1]) < a.min_box_side;
        let species = without(species, &a.ignore_species);
        if species.is_empty() || small {
            continue; // too little of the animal to name it
        }
        // first maximum, like Python's max(dict, key=dict.get)
        let (top, top_p) = species.iter().fold(species[0], |best, s| if s.1 > best.1 { *s } else { best });
        if top == MOOSE {
            confirmed.insert(MOOSE);
        } else if species.iter().find(|s| s.0 == MOOSE).map_or(0.0, |s| s.1) >= a.smooth_min_moose {
            unsettled.insert(MOOSE);
        }
        // Which label the top species names, and the probability its thresholds apply to.
        let named: Option<(&str, f64)> = if is_canid(top) {
            // Prefer wild_canid: only a near-certain dog is called a dog (pets are domestic dogs).
            let p_dog = species.iter().find(|s| s.0 == DOG).map_or(0.0, |s| s.1);
            if p_dog > a.dog_min_confidence {
                Some((DOG, p_dog))
            } else {
                Some((WILD_CANID, species.iter().filter(|s| is_canid(s.0)).map(|s| s.1).sum()))
            }
        } else {
            NAMED_SPECIES.iter().find(|s| **s == top).map(|s| (*s, top_p))
        };
        match named {
            Some((label, p)) if p >= a.other_min_confidence => {
                confirmed.insert(label);
            }
            Some((label, p)) if p >= a.unsettled_min => {
                unsettled.insert(label);
            }
            Some(_) => {}
            None if top != MOOSE && top_p >= a.other_min_confidence => distractor = true, // e.g. a raccoon: event consensus must not call it a moose
            None => {}
        }
    }
    let unsettled: Vec<&str> = unsettled.difference(&confirmed).copied().collect();
    PhotoLabels {
        path: path.to_path_buf(),
        animal_sure,
        distractor,
        confirmed: ordered(confirmed),
        unsettled: ordered(unsettled),
        smoothed: vec![],
        carried: vec![],
        from_event: vec![],
        probabilities: json!({"animal": p_animal, "human": p_human, "species": p_species}),
        cached,
        manual: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::UNIDENTIFIED;
    use clap::Parser;

    #[derive(Parser)]
    struct T {
        #[command(flatten)]
        l: LabelArgs,
    }

    fn args() -> LabelArgs {
        T::parse_from(["t"]).l
    }

    fn animal(conf: f64, species: Value) -> Value {
        json!({"label": "animal", "confidence": conf, "box": [0.0, 0.0, 1.0, 1.0], "species": species})
    }

    fn keywords(dets: Vec<Value>) -> (Vec<String>, Vec<String>) {
        let l = labels_from_raw(Path::new("p"), &json!({ "detections": dets }), &args(), false);
        (l.keywords(), l.unsettled)
    }

    #[test]
    fn rules() {
        assert_eq!(keywords(vec![animal(0.9, json!({"moose": 0.45, "deer": 0.40, "elk": 0.15}))]).0, vec!["moose"]);
        assert_eq!(keywords(vec![animal(0.9, json!({"deer": 0.45, "moose": 0.05, "elk": 0.5}))]).0, vec!["elk"]);
        let (k, u) = keywords(vec![animal(0.9, json!({"deer": 0.45, "moose": 0.15, "coyote": 0.4}))]);
        assert_eq!((k, u), (vec![UNIDENTIFIED.to_string()], vec!["deer".to_string(), "moose".to_string()]));
        let person = json!({"label": "person", "confidence": 0.8, "box": [0.0, 0.0, 1.0, 1.0]});
        assert_eq!(keywords(vec![person]).0, vec!["human"]);
        // a weak person box is an animal, and only an unsettled human
        let weak = json!({"label": "person", "confidence": 0.5, "box": [0.0, 0.0, 1.0, 1.0]});
        assert_eq!(keywords(vec![weak]), (vec![UNIDENTIFIED.to_string()], vec!["human".to_string()]));
        let vehicle = json!({"label": "vehicle", "confidence": 0.9, "box": [0.0, 0.0, 1.0, 1.0]});
        assert_eq!(keywords(vec![animal(0.3, json!({"moose": 0.9})), vehicle]).0, vec!["no_animal"]);
        let sliver = json!({"label": "animal", "confidence": 0.9, "box": [0.16, 0.97, 0.25, 1.0], "species": {"dog": 0.75, "moose": 0.05}});
        assert_eq!(keywords(vec![sliver]), (vec![UNIDENTIFIED.to_string()], vec![]));
    }

    #[test]
    fn ignored_species_cannot_be_top() {
        let cow_moose = || animal(0.9, json!({"moose": 0.2, "deer": 0.05, "cow": 0.75}));
        assert_eq!(keywords(vec![cow_moose()]).0, vec![UNIDENTIFIED]);
        let mut a = args();
        a.ignore_species = vec!["cow".into()];
        let l = labels_from_raw(Path::new("p"), &json!({"detections": [cow_moose()]}), &a, false);
        assert_eq!(l.keywords(), vec!["moose"]);
        // deer becomes top without horse, but 0.3 is still below other_min_confidence: only unsettled
        let horse_deer = animal(0.9, json!({"deer": 0.3, "moose": 0.0, "elk": 0.2, "horse": 0.5}));
        a.ignore_species = vec!["horse".into()];
        let l = labels_from_raw(Path::new("p"), &json!({"detections": [horse_deer]}), &a, false);
        assert_eq!((l.keywords(), l.unsettled), (vec![UNIDENTIFIED.to_string()], vec!["deer".to_string()]));
        assert_eq!(l.probabilities["species"]["horse"], json!(0.5)); // stored raw
    }

    #[test]
    fn confident_distractor_is_flagged() {
        let l = |sp| labels_from_raw(Path::new("p"), &json!({"detections": [animal(0.9, sp)]}), &args(), false);
        assert!(l(json!({"moose": 0.1, "raccoon": 0.9})).distractor);
        assert!(!l(json!({"moose": 0.3, "raccoon": 0.4, "deer": 0.3})).distractor);
        assert!(!l(json!({"moose": 0.1, "coyote": 0.9})).distractor); // a wild canid is named, not a distractor
    }

    #[test]
    fn canids_prefer_wild_canid_unless_surely_a_dog() {
        let k = |sp| keywords(vec![animal(0.9, sp)]);
        assert_eq!(k(json!({"dog": 0.95, "coyote": 0.04, "moose": 0.01})).0, vec!["dog"]);
        assert_eq!(k(json!({"dog": 0.9, "coyote": 0.09, "moose": 0.01})).0, vec![WILD_CANID]); // not > 0.9
        assert_eq!(k(json!({"dog": 0.3, "coyote": 0.25, "fox": 0.05, "moose": 0.4})).0, vec![MOOSE]); // moose on top
        assert_eq!(k(json!({"coyote": 0.3, "dog": 0.25, "deer": 0.25, "moose": 0.2})).0, vec![WILD_CANID]); // canids 0.55
        assert_eq!(k(json!({"fox": 0.35, "deer": 0.33, "moose": 0.32})), (vec![UNIDENTIFIED.to_string()], vec![WILD_CANID.to_string(), MOOSE.to_string()]));
        assert_eq!(k(json!({"turkey": 0.8, "bird": 0.2})).0, vec!["turkey"]);
        let mut a = args();
        a.dog_min_confidence = 0.5;
        let l = labels_from_raw(Path::new("p"), &json!({"detections": [animal(0.9, json!({"dog": 0.6, "coyote": 0.4}))]}), &a, false);
        assert_eq!(l.keywords(), vec!["dog"]);
    }

    #[test]
    fn python_json_formatting() {
        let v = json!({"b": [1.0, 0.2, "x"], "a": {"z": null, "y": 0.06}});
        assert_eq!(py_json(&v), r#"{"a": {"y": 0.06, "z": null}, "b": [1.0, 0.2, "x"]}"#);
    }
}
