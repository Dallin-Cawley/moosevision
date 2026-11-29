//! Event rules, matching moose-identifier's SORTING_RULES.md (port of `sorting/rules.py`).
//!
//! - Labels are these animals, in this order: human, dog, wild_canid, cougar, deer, elk, turkey, moose
//!   (moose-identifier has the six without wild_canid and turkey).
//!   A photo with an animal none of them explains is `unidentified`; no animal is `no_animal`.
//! - Only photos with an animal take part in events. A photo with an animal taken 10 minutes
//!   or more after the previous one starts a new event (exactly 10:00 is a gap). No maximum length.
//! - Event name: every animal identified in it, moose first, then the order above;
//!   `unidentified` only when nothing was identified. Folder: `<YYYY-MM-DD>_<HHMMSS>_<name>`.
//! - Smoothing: a photo gains an animal it was unsettled about when the photo directly before
//!   or after it (less than 10 minutes away) has it confirmed. Additions never chain.
//! - Carry-over (not in moose-identifier): an unidentified animal photo taken at most
//!   `carry_moose_secs` after a photo with moose becomes moose too. Only the previous photo's own
//!   labels count (confirmed or smoothed), so it never chains; the same guards as event consensus apply.
//! - Event consensus (not in moose-identifier): in an event with at least `event_moose_min` moose
//!   photos and no dog/cougar/deer/elk, an unidentified animal photo becomes moose, unless its
//!   own box was confidently another species or it is unsettled about dog/cougar/deer/elk.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use chrono::{NaiveDateTime, TimeDelta};
use serde_json::Value;

pub const ANIMALS: [&str; 8] = ["human", "dog", "wild_canid", "cougar", "deer", "elk", "turkey", "moose"];
pub const MOOSE: &str = "moose";
pub const DOG: &str = "dog";
pub const WILD_CANID: &str = "wild_canid";
pub const NO_ANIMAL: &str = "no_animal";
pub const UNIDENTIFIED: &str = "unidentified";
pub const UNSURE_DIR: &str = "unsure";

pub fn window() -> TimeDelta {
    TimeDelta::minutes(10)
}

/// The given animals in ANIMALS order, without duplicates.
pub fn ordered<'a>(animals: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let present: BTreeSet<&str> = animals.into_iter().collect();
    ANIMALS.iter().filter(|a| present.contains(*a)).map(|a| a.to_string()).collect()
}

#[derive(Debug, Clone)]
pub struct PhotoLabels {
    #[allow(dead_code)] // kept for debugging output and tests
    pub path: PathBuf,
    pub animal_sure: bool,
    /// a box confidently won by a distractor species (e.g. raccoon)
    pub distractor: bool,
    pub confirmed: Vec<String>,
    pub unsettled: Vec<String>,
    pub smoothed: Vec<String>,
    /// added by carry-over from the previous photo
    pub carried: Vec<String>,
    /// added by event consensus
    pub from_event: Vec<String>,
    pub probabilities: Value,
    pub cached: bool,
    /// Labels a person gave this photo. They replace everything the model and the rules decided.
    pub manual: Option<Vec<String>>,
}

impl PhotoLabels {
    /// A photo with no model result, labelled by hand.
    pub fn from_manual(path: PathBuf, labels: Vec<String>) -> PhotoLabels {
        let mut l = PhotoLabels {
            path,
            animal_sure: false,
            distractor: false,
            confirmed: vec![],
            unsettled: vec![],
            smoothed: vec![],
            carried: vec![],
            from_event: vec![],
            probabilities: Value::Null,
            cached: true,
            manual: None,
        };
        l.set_manual(labels);
        l
    }

    /// Replace what the model decided with a person's labels. They are `confirmed` (so they still
    /// help neighbouring photos through smoothing), and no rule can change them.
    pub fn set_manual(&mut self, labels: Vec<String>) {
        self.animal_sure = labels.iter().any(|l| l != NO_ANIMAL);
        self.distractor = false;
        self.confirmed = labels.iter().filter(|l| *l != NO_ANIMAL && *l != UNIDENTIFIED).cloned().collect();
        self.unsettled.clear();
        self.smoothed.clear();
        self.carried.clear();
        self.from_event.clear();
        self.manual = Some(labels);
    }

    pub fn animals(&self) -> Vec<String> {
        if self.manual.is_some() {
            return self.confirmed.clone(); // may include labels of the person's own, like bobcat
        }
        ordered(self.confirmed.iter().chain(&self.smoothed).chain(&self.carried).chain(&self.from_event).map(String::as_str))
    }

    pub fn has_animal(&self) -> bool {
        self.animal_sure || !self.animals().is_empty()
    }

    pub fn keywords(&self) -> Vec<String> {
        if let Some(m) = &self.manual {
            return m.clone();
        }
        let animals = self.animals();
        if !animals.is_empty() {
            animals
        } else if self.has_animal() {
            vec![UNIDENTIFIED.into()]
        } else {
            vec![NO_ANIMAL.into()]
        }
    }
}

/// `timeline`: every photo of the run in time order (including unlabelled ones).
pub fn smooth(labels: &mut HashMap<PathBuf, PhotoLabels>, timeline: &[(PathBuf, NaiveDateTime)]) {
    let mut additions: Vec<(PathBuf, Vec<String>)> = Vec::new();
    for (i, (path, taken)) in timeline.iter().enumerate() {
        let Some(own) = labels.get(path) else { continue };
        if own.unsettled.is_empty() {
            continue;
        }
        let mut borrowed: BTreeSet<&str> = BTreeSet::new();
        for j in [i.checked_sub(1), Some(i + 1)].into_iter().flatten() {
            let Some((other_path, other_taken)) = timeline.get(j) else { continue };
            let Some(other) = labels.get(other_path) else { continue };
            if (*other_taken - *taken).abs() < window() {
                for a in &own.unsettled {
                    if other.confirmed.contains(a) {
                        borrowed.insert(a);
                    }
                }
            }
        }
        if !borrowed.is_empty() {
            additions.push((path.clone(), ordered(borrowed)));
        }
    }
    for (path, add) in additions {
        if let Some(l) = labels.get_mut(&path) {
            l.smoothed = add;
        }
    }
}

/// Animals other than moose and human: seeing one stops carry-over and event consensus.
const OTHER_ANIMALS: [&str; 6] = ["dog", "wild_canid", "cougar", "deer", "elk", "turkey"];

impl PhotoLabels {
    /// An animal is there but nothing names it, and nothing suggests it's another species.
    fn could_be_moose(&self) -> bool {
        self.manual.is_none()
            && self.has_animal() && self.animals().is_empty() && !self.distractor && !self.unsettled.iter().any(|x| OTHER_ANIMALS.contains(&x.as_str()))
    }
}

/// Carry-over (see the module docs). `timeline`: every photo of the run in time order.
/// Returns how many photos it labelled.
pub fn carry_moose(labels: &mut HashMap<PathBuf, PhotoLabels>, timeline: &[(PathBuf, NaiveDateTime)], max_secs: f64) -> usize {
    if max_secs <= 0.0 {
        return 0;
    }
    let max_gap = TimeDelta::milliseconds((max_secs * 1000.0).round() as i64);
    let mut carry: Vec<PathBuf> = Vec::new();
    for pair in timeline.windows(2) {
        let ((prev_path, prev_taken), (path, taken)) = (&pair[0], &pair[1]);
        let (Some(prev), Some(own)) = (labels.get(prev_path), labels.get(path)) else { continue };
        if *taken - *prev_taken <= max_gap && prev.animals().iter().any(|a| a == MOOSE) && own.could_be_moose() {
            carry.push(path.clone());
        }
    }
    for p in &carry {
        if let Some(l) = labels.get_mut(p) {
            l.carried = vec![MOOSE.into()];
        }
    }
    carry.len()
}

/// Event consensus (see the module docs). Returns how many photos it labelled.
/// The events don't change: only photos already in a moose event gain moose.
pub fn fill_from_events(labels: &mut HashMap<PathBuf, PhotoLabels>, events: &[Event], min_moose: usize) -> usize {
    if min_moose == 0 {
        return 0;
    }
    let mut filled = 0;
    for e in events {
        let animals: Vec<Vec<String>> = e.photos.iter().filter_map(|p| labels.get(p)).map(PhotoLabels::animals).collect();
        let moose = animals.iter().filter(|a| a.iter().any(|x| x == MOOSE)).count();
        let others = animals.iter().flatten().any(|x| OTHER_ANIMALS.contains(&x.as_str()));
        if moose < min_moose || others {
            continue;
        }
        for p in &e.photos {
            let Some(l) = labels.get_mut(p) else { continue };
            if l.could_be_moose() {
                l.from_event = vec![MOOSE.into()];
                filled += 1;
            }
        }
    }
    filled
}

/// Moose first, then ANIMALS order, then any other (manually given) animals alphabetically.
pub fn event_name<'a>(animals: impl IntoIterator<Item = &'a str>) -> String {
    let present: BTreeSet<&str> = animals.into_iter().collect();
    let mut order = vec![MOOSE];
    order.extend(ANIMALS.iter().copied().filter(|a| *a != MOOSE));
    let mut name: Vec<&str> = order.iter().copied().filter(|a| present.contains(a)).collect();
    name.extend(present.iter().copied().filter(|a| !order.contains(a) && *a != UNIDENTIFIED && *a != NO_ANIMAL));
    if !name.is_empty() {
        name.join("-")
    } else if present.contains(UNIDENTIFIED) {
        UNIDENTIFIED.into()
    } else {
        String::new()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub start: NaiveDateTime,
    pub end: NaiveDateTime,
    pub animals: Vec<String>, // in event_name order
    pub photos: Vec<PathBuf>, // in time order
}

impl Event {
    pub fn name(&self) -> String {
        event_name(self.animals.iter().map(String::as_str))
    }

    pub fn kind(&self) -> &'static str {
        if self.animals == [MOOSE] {
            "moose"
        } else if self.animals.iter().any(|a| a == MOOSE) {
            "mixed"
        } else {
            "other"
        }
    }

    pub fn folder(&self) -> String {
        format!("{}_{}", self.start.format("%Y-%m-%d_%H%M%S"), self.name())
    }
}

/// (path, capture time, labels) → events in time order. Empty labels = no animal, left out.
/// Sorting is stable, so photos with the same time keep their input order.
pub fn group_events(photos: &[(PathBuf, NaiveDateTime, Vec<String>)]) -> Vec<Event> {
    let mut with_animals: Vec<&(PathBuf, NaiveDateTime, Vec<String>)> = photos.iter().filter(|p| !p.2.is_empty()).collect();
    with_animals.sort_by_key(|p| p.1);
    let mut groups: Vec<Vec<&(PathBuf, NaiveDateTime, Vec<String>)>> = Vec::new();
    for item in with_animals {
        let new = match groups.last() {
            None => true,
            Some(g) => item.1 - g.last().expect("non-empty group").1 >= window(),
        };
        if new {
            groups.push(Vec::new());
        }
        groups.last_mut().expect("just pushed").push(item);
    }
    groups
        .into_iter()
        .map(|g| {
            let animals: BTreeSet<&str> = g.iter().flat_map(|p| p.2.iter().map(String::as_str)).collect();
            let name = event_name(animals);
            Event {
                start: g[0].1,
                end: g[g.len() - 1].1,
                animals: name.split('-').map(String::from).collect(),
                photos: g.iter().map(|p| p.0.clone()).collect(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn at(secs: i64) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2024, 10, 30).unwrap().and_hms_opt(16, 28, 4).unwrap() + TimeDelta::seconds(secs)
    }

    fn p(name: &str, secs: i64, labels: &[&str]) -> (PathBuf, NaiveDateTime, Vec<String>) {
        (PathBuf::from(name), at(secs), labels.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn gaps_and_edges() {
        assert_eq!(group_events(&[p("a", 0, &["moose"]), p("b", 599, &["moose"]), p("c", 1198, &["moose"])]).len(), 1);
        assert_eq!(group_events(&[p("a", 0, &["moose"]), p("b", 600, &["moose"])]).len(), 2);
        let ev = group_events(&[p("a", 0, &["moose"]), p("e1", 300, &[]), p("e2", 720, &[]), p("b", 840, &["moose"])]);
        assert_eq!(ev.len(), 2);
        let long: Vec<_> = (0..36).map(|i| p(&i.to_string(), i * 300, &["moose"])).collect();
        let ev = group_events(&long);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].end - ev[0].start, TimeDelta::minutes(175));
    }

    #[test]
    fn names() {
        assert_eq!(event_name(["deer", "moose"]), "moose-deer");
        assert_eq!(event_name(["elk", "moose", "dog", "human"]), "moose-human-dog-elk");
        assert_eq!(event_name(["dog", "human"]), "human-dog");
        assert_eq!(event_name(["unidentified"]), "unidentified");
        assert_eq!(event_name(["moose", "unidentified"]), "moose");
        assert_eq!(event_name(["bobcat", "deer", "moose"]), "moose-deer-bobcat");
        assert_eq!(event_name(["bobcat", "unidentified"]), "bobcat");
    }

    #[test]
    fn manual_labels_are_final() {
        let manual = |path: &str, labels: &[&str]| {
            let mut l = lab(path, &[], &["moose"]);
            l.set_manual(labels.iter().map(|s| s.to_string()).collect());
            l
        };
        // b: unsettled moose next to a moose, but a person said deer: smoothing leaves it alone.
        // c: unidentified by hand right after a moose: carry-over leaves it alone.
        // d: a person's own label, kept as given, and it still lets e borrow nothing it wasn't unsure of.
        let mut labels: HashMap<PathBuf, PhotoLabels> =
            [lab("a", &["moose"], &[]), manual("b", &["deer"]), manual("c", &["unidentified"]), manual("d", &["bobcat"]), manual("n", &["no_animal"])]
                .into_iter()
                .map(|l| (l.path.clone(), l))
                .collect();
        let timeline: Vec<(PathBuf, NaiveDateTime)> = [("a", 0), ("b", 2), ("c", 4), ("d", 6), ("n", 8)].iter().map(|(p, s)| (PathBuf::from(*p), at(*s))).collect();
        smooth(&mut labels, &timeline);
        assert_eq!(carry_moose(&mut labels, &timeline, 10.0), 0);
        let grouped: Vec<_> = timeline.iter().map(|(p, t)| (p.clone(), *t, if labels[p].has_animal() { labels[p].keywords() } else { vec![] })).collect();
        let events = group_events(&grouped);
        assert_eq!(fill_from_events(&mut labels, &events, 1), 0);
        let k = |p: &str| labels[&PathBuf::from(p)].keywords();
        assert_eq!((k("b"), k("c"), k("d"), k("n")), (vec!["deer".to_string()], vec![UNIDENTIFIED.to_string()], vec!["bobcat".to_string()], vec![NO_ANIMAL.to_string()]));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].name(), "moose-deer-bobcat");
        assert_eq!(events[0].photos.len(), 4); // no_animal is in no event
        // a manual moose feeds smoothing of an unsure neighbour
        let mut labels: HashMap<PathBuf, PhotoLabels> = [manual("m", &["moose"]), lab("u", &[], &["moose"])].into_iter().map(|l| (l.path.clone(), l)).collect();
        smooth(&mut labels, &[("m".into(), at(0)), ("u".into(), at(5))]);
        assert_eq!(labels[&PathBuf::from("u")].keywords(), vec!["moose"]);
    }

    #[test]
    fn worked_example() {
        let ev = group_events(&[
            p("moose1", 0, &["moose"]),
            p("deer", 180, &["deer"]),
            p("empty", 540, &[]),
            p("moose2", 840, &["moose"]),
            p("blurry", 960, &[]),
            p("walker", 2400, &["human", "dog"]),
        ]);
        let got: Vec<_> = ev.iter().map(|e| (e.folder(), e.kind(), e.photos.len())).collect();
        assert_eq!(
            got,
            vec![
                ("2024-10-30_162804_moose-deer".to_string(), "mixed", 2),
                ("2024-10-30_164204_moose".to_string(), "moose", 1),
                ("2024-10-30_170804_human-dog".to_string(), "other", 1),
            ]
        );
    }

    fn lab(path: &str, confirmed: &[&str], unsettled: &[&str]) -> PhotoLabels {
        PhotoLabels {
            path: path.into(),
            animal_sure: true,
            distractor: false,
            confirmed: confirmed.iter().map(|s| s.to_string()).collect(),
            unsettled: unsettled.iter().map(|s| s.to_string()).collect(),
            smoothed: vec![],
            carried: vec![],
            from_event: vec![],
            probabilities: Value::Null,
            cached: false,
            manual: None,
        }
    }

    #[test]
    fn smoothing_from_direct_neighbour_never_chains() {
        let mut labels: HashMap<PathBuf, PhotoLabels> =
            [lab("a", &["moose"], &[]), lab("b", &["deer"], &["moose"]), lab("c", &["deer"], &["moose"])]
                .into_iter()
                .map(|l| (l.path.clone(), l))
                .collect();
        let timeline = vec![("a".into(), at(0)), ("b".into(), at(60)), ("c".into(), at(120))];
        smooth(&mut labels, &timeline);
        assert_eq!(labels[&PathBuf::from("b")].keywords(), vec!["deer", "moose"]);
        assert_eq!(labels[&PathBuf::from("c")].keywords(), vec!["deer"]);
    }

    #[test]
    fn smoothing_needs_neighbour_within_window() {
        let mut labels: HashMap<PathBuf, PhotoLabels> =
            [lab("a", &["moose"], &[]), lab("b", &[], &["moose"])].into_iter().map(|l| (l.path.clone(), l)).collect();
        smooth(&mut labels, &[("a".into(), at(0)), ("b".into(), at(600))]);
        assert!(labels[&PathBuf::from("b")].smoothed.is_empty());
    }

    fn consensus(photos: Vec<PhotoLabels>, min: usize) -> (HashMap<PathBuf, PhotoLabels>, usize) {
        let mut labels: HashMap<PathBuf, PhotoLabels> = photos.into_iter().map(|l| (l.path.clone(), l)).collect();
        let mut names: Vec<&str> = labels.keys().filter_map(|p| p.to_str()).collect();
        names.sort();
        let grouped: Vec<_> = names.iter().enumerate().map(|(i, n)| (PathBuf::from(n), at(i as i64 * 10), labels[&PathBuf::from(n)].keywords())).collect();
        let events = group_events(&grouped);
        let n = fill_from_events(&mut labels, &events, min);
        (labels, n)
    }

    #[test]
    fn event_consensus() {
        let mut coyote = lab("e", &[], &[]);
        coyote.distractor = true;
        let photos = || vec![lab("a", &["moose"], &[]), lab("b", &["moose"], &[]), lab("c", &["moose"], &[]), lab("d", &[], &[]), coyote.clone(), lab("f", &[], &["deer"])];
        let (l, n) = consensus(photos(), 3);
        assert_eq!(n, 1);
        assert_eq!(l[&PathBuf::from("d")].keywords(), vec!["moose"]);
        assert_eq!(l[&PathBuf::from("e")].keywords(), vec![UNIDENTIFIED]); // confident coyote
        assert_eq!(l[&PathBuf::from("f")].keywords(), vec![UNIDENTIFIED]); // maybe a deer
        assert_eq!(consensus(photos(), 4).1, 0); // too few moose
        assert_eq!(consensus(photos(), 0).1, 0); // off
        let mut with_deer = photos();
        with_deer.push(lab("g", &["deer"], &[]));
        assert_eq!(consensus(with_deer, 3).1, 0); // another species in the event
    }

    #[test]
    fn carry_over_from_recent_moose_never_chains() {
        let mut coyote = lab("d", &[], &[]);
        coyote.distractor = true;
        let mut labels: HashMap<PathBuf, PhotoLabels> =
            [lab("a", &["moose"], &[]), lab("b", &[], &[]), lab("c", &[], &[]), lab("e", &["moose"], &[]), coyote, lab("f", &["moose"], &[]), lab("g", &[], &[])]
                .into_iter()
                .map(|l| (l.path.clone(), l))
                .collect();
        let timeline: Vec<(PathBuf, NaiveDateTime)> =
            [("a", 0), ("b", 5), ("c", 8), ("e", 100), ("d", 102), ("f", 200), ("g", 230)].iter().map(|(p, s)| (PathBuf::from(*p), at(*s))).collect();
        let mut off = labels.clone();
        assert_eq!(carry_moose(&mut off, &timeline, 0.0), 0);
        assert_eq!(carry_moose(&mut labels, &timeline, 10.0), 1);
        assert_eq!(labels[&PathBuf::from("b")].keywords(), vec!["moose"]); // 5 s after a moose
        assert_eq!(labels[&PathBuf::from("c")].keywords(), vec![UNIDENTIFIED]); // no chaining
        assert_eq!(labels[&PathBuf::from("d")].keywords(), vec![UNIDENTIFIED]); // confident coyote
        assert_eq!(labels[&PathBuf::from("g")].keywords(), vec![UNIDENTIFIED]); // 30 s later: too long
    }
}
