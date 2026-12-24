//! What changed between two IFC files, record by record, as ifcmerge sees
//! it: records are matched by their STEP `#id`, never by their text, and
//! the header is left out.
//!
//! This is the entity diff of the round-trip test plan with Bonsai (its
//! H1): Bonsai's own history gives, for each saved edit, how many records
//! were added, removed and modified, and a CreaBIM save of the same edit is
//! measured the same way. It also counts how far a file keeps ifcmerge's
//! three rules:
//! 1. ids stay put: an object with a GlobalId (an element, a property
//!    set, a relation) keeps its `#id`;
//! 2. edits happen in place: a changed record keeps its `#id`, and an id
//!    is not handed to something else;
//! 3. new ids only go up: a new record gets an id above every id before.
//!
//! It measures only.

use crate::step_read::{parse, Entity, StepError, StepFile, Value};
use std::collections::HashMap;

/// The records two files differ by.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EntityDiff {
    /// Ids only in the second file.
    pub added: usize,
    /// Ids only in the first file.
    pub removed: usize,
    /// Ids in both files holding a different record.
    pub modified: usize,
    /// Ids in both files holding the same record.
    pub same: usize,
    /// Of `modified`: the id now holds something else, an element with
    /// another GlobalId, or a record of another class with no GlobalId
    /// on one side. Rule 2 says an id is never handed on.
    pub reused: usize,
    /// Of `added`: new ids at or below the first file's highest id.
    /// Rule 3 says new ids only go up.
    pub added_below_top: usize,
    /// The first file's highest id.
    pub top: u64,
    /// Elements (records with a GlobalId) in both files.
    pub elements_in_both: usize,
    /// Of those, on a different `#id` in the second file (rule 1).
    pub renumbered: usize,
    /// By class: added, removed, modified; most changes first.
    pub by_class: Vec<(String, [usize; 3])>,
    /// Each changed element, `+`, `−` or `~` then its class, name and
    /// GlobalId, sorted.
    pub elements: Vec<String>,
    /// Records neither file could be read for (a damaged line is skipped
    /// by the reader, so it would show as removed or added).
    pub unreadable: usize,
}

impl EntityDiff {
    /// `+added −removed ~modified`, the form Bonsai's diffs are quoted in.
    pub fn summary(&self) -> String {
        format!("+{} −{} ~{}", self.added, self.removed, self.modified)
    }

    /// Nothing changed but the header.
    pub fn is_empty(&self) -> bool {
        self.added + self.removed + self.modified == 0
    }
}

/// Diff two IFC files given as text.
pub fn diff_text(a: &str, b: &str) -> Result<EntityDiff, StepError> {
    Ok(diff(&parse(a)?, &parse(b)?))
}

/// Diff two parsed IFC files.
pub fn diff(a: &StepFile, b: &StepFile) -> EntityDiff {
    let mut d = EntityDiff {
        top: a.entities.keys().copied().max().unwrap_or(0),
        unreadable: a.errors.len() + b.errors.len(),
        ..Default::default()
    };
    let mut by_class: HashMap<&str, [usize; 3]> = HashMap::new();
    let mut elements = vec![];

    for (id, ea) in &a.entities {
        match b.get(*id) {
            None => {
                d.removed += 1;
                by_class.entry(&ea.class).or_default()[1] += 1;
                if let Some(g) = global_id(ea) {
                    elements.push(element_line('−', ea, g));
                }
            }
            Some(eb) if eb == ea => d.same += 1,
            Some(eb) => {
                d.modified += 1;
                by_class.entry(&eb.class).or_default()[2] += 1;
                let reused = match (global_id(ea), global_id(eb)) {
                    // an element may change class in place (IfcActuator to
                    // IfcDoor), but not GlobalId
                    (Some(ga), Some(gb)) => ga != gb,
                    (None, None) => ea.class != eb.class,
                    // an element on one side, something else on the other
                    _ => true,
                };
                d.reused += usize::from(reused);
                if let Some(g) = global_id(eb) {
                    elements.push(element_line('~', eb, g));
                }
            }
        }
    }
    for (id, eb) in &b.entities {
        if a.get(*id).is_none() {
            d.added += 1;
            d.added_below_top += usize::from(*id <= d.top);
            by_class.entry(&eb.class).or_default()[0] += 1;
            if let Some(g) = global_id(eb) {
                elements.push(element_line('+', eb, g));
            }
        }
    }

    // rule 1: the same element, found by its GlobalId, on another #id
    fn ids_of(f: &StepFile) -> HashMap<&str, u64> {
        let mut m = HashMap::new();
        for (id, e) in &f.entities {
            if let Some(g) = global_id(e) {
                // a file with a GlobalId twice keeps its lowest id
                m.entry(g)
                    .and_modify(|v: &mut u64| *v = (*v).min(*id))
                    .or_insert(*id);
            }
        }
        m
    }
    let (ga, gb) = (ids_of(a), ids_of(b));
    for (g, ia) in &ga {
        if let Some(ib) = gb.get(g) {
            d.elements_in_both += 1;
            d.renumbered += usize::from(ia != ib);
        }
    }

    let mut by_class: Vec<(String, [usize; 3])> = by_class
        .into_iter()
        .map(|(c, n)| (c.to_string(), n))
        .collect();
    by_class.sort_by(|(c1, n1), (c2, n2)| {
        let t = |n: &[usize; 3]| n.iter().sum::<usize>();
        t(n2).cmp(&t(n1)).then_with(|| c1.cmp(c2))
    });
    d.by_class = by_class;
    elements.sort();
    d.elements = elements;
    d
}

/// The record's GlobalId, if its first value is one: 22 characters of
/// IFC's base-64 alphabet, the first standing for the top two of 128 bits
/// (so `0` to `3`). Every IfcRoot record starts with one; a property
/// or a material whose name happens to look like one is the rare miss.
fn global_id(e: &Entity) -> Option<&str> {
    let Value::Str(s) = e.arg(0) else {
        return None;
    };
    let b = s.as_bytes();
    let ok = b.len() == 22
        && (b'0'..=b'3').contains(&b[0])
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'$');
    ok.then_some(s.as_str())
}

/// `+ IFCWALL 'Wall A' (2O2Fr$t4X7Zf8NOew3FLOH)`.
fn element_line(sign: char, e: &Entity, g: &str) -> String {
    match e.arg(2).as_str() {
        Some(n) if !n.is_empty() => format!("{sign} {} '{n}' ({g})", e.class),
        _ => format!("{sign} {} ({g})", e.class),
    }
}

/// The diff as a Markdown report: the summary, ifcmerge's three rules, the
/// changes by class, and the first `max_elements` changed elements.
pub fn report(d: &EntityDiff, max_elements: usize) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    let _ = writeln!(
        s,
        "**{}** by `#id` ({} records the same)\n",
        d.summary(),
        d.same
    );
    let _ = writeln!(
        s,
        "- Rule 1, ids stay put: {} of {} objects with a GlobalId in both files are on a different `#id`",
        d.renumbered, d.elements_in_both
    );
    let _ = writeln!(
        s,
        "- Rule 2, edits in place: {} of the {} modified ids now hold something else",
        d.reused, d.modified
    );
    let _ = writeln!(
        s,
        "- Rule 3, new ids only go up: {} of the {} added ids are at or below the first file's highest, #{}",
        d.added_below_top, d.added, d.top
    );
    if d.unreadable > 0 {
        let _ = writeln!(
            s,
            "- {} records could not be read and count as removed or added",
            d.unreadable
        );
    }
    if !d.by_class.is_empty() {
        let _ = writeln!(
            s,
            "\n| Class | Added | Removed | Modified |\n|---|---:|---:|---:|"
        );
        for (c, [a, r, m]) in &d.by_class {
            let _ = writeln!(s, "| {c} | {a} | {r} | {m} |");
        }
    }
    if !d.elements.is_empty() && max_elements > 0 {
        let _ = writeln!(
            s,
            "\nObjects with a GlobalId changed ({}):\n",
            d.elements.len()
        );
        for e in d.elements.iter().take(max_elements) {
            let _ = writeln!(s, "- {e}");
        }
        if d.elements.len() > max_elements {
            let _ = writeln!(s, "- … and {} more", d.elements.len() - max_elements);
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const GA: &str = "2O2Fr$t4X7Zf8NOew3FLOH";
    const GB: &str = "1hqIFTRjfV6AWq_bMtnZwI";

    /// A STEP file with these data records and a header of its own.
    fn file(stamp: &str, records: &[&str]) -> String {
        format!(
            "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('ViewDefinition [DesignTransferView]'),'2;1');\nFILE_NAME('house.ifc','{stamp}',(''),(''),'IfcOpenShell','Bonsai','');\nFILE_SCHEMA(('IFC4'));\nENDSEC;\nDATA;\n{}\nENDSEC;\nEND-ISO-10303-21;\n",
            records.join("\n")
        )
    }

    fn wall(id: u64, g: &str, name: &str) -> String {
        format!("#{id}=IFCWALL('{g}',$,'{name}',$,$,#2,$,$,.STANDARD.);")
    }

    fn d(a: &[&str], b: &[&str]) -> EntityDiff {
        diff_text(
            &file("2025-02-24T11:16:00", a),
            &file("2026-12-04T09:00:00", b),
        )
        .unwrap()
    }

    #[test]
    fn a_save_with_no_edits_differs_only_in_the_header() {
        let w = wall(10, GA, "Wall A");
        let recs = [
            "#1=IFCCARTESIANPOINT((0.,0.,0.));",
            "#2=IFCLOCALPLACEMENT($,$);",
            &w,
        ];
        let r = d(&recs, &recs);
        assert!(r.is_empty(), "{r:?}");
        assert_eq!((r.same, r.elements_in_both, r.renumbered), (3, 1, 0));
        assert_eq!(r.summary(), "+0 −0 ~0");
    }

    #[test]
    fn records_are_matched_by_id_not_by_text_layout() {
        // the same values written differently are the same record
        let r = d(
            &["#1=IFCCARTESIANPOINT((0.,1.5,0.));"],
            &["#1 = IFCCARTESIANPOINT ( ( 0.0 , 1.50 , 0. ) ) ;"],
        );
        assert!(r.is_empty(), "{r:?}");
    }

    #[test]
    fn an_edit_in_place_is_one_modified_record() {
        let a = wall(10, GA, "Wall A");
        let b = wall(10, GA, "Wall A, taller");
        let r = d(
            &["#2=IFCLOCALPLACEMENT($,$);", &a],
            &["#2=IFCLOCALPLACEMENT($,$);", &b],
        );
        assert_eq!((r.added, r.removed, r.modified, r.reused), (0, 0, 1, 0));
        assert_eq!(
            r.elements,
            vec![format!("~ IFCWALL 'Wall A, taller' ({GA})")]
        );
        assert_eq!(r.by_class, vec![("IFCWALL".to_string(), [0, 0, 1])]);
    }

    #[test]
    fn a_class_change_on_the_same_element_is_an_edit_not_a_reused_id() {
        // Bonsai lesson 056: an IfcActuator becomes an IfcDoor on its id
        let a = format!("#10=IFCACTUATOR('{GA}',$,'Thing',$,$,$,$,$,$);");
        let b = format!("#10=IFCDOOR('{GA}',$,'Thing',$,$,$,$,$,$,$,$,$,$);");
        let r = d(&[&a], &[&b]);
        assert_eq!((r.modified, r.reused), (1, 0));
    }

    #[test]
    fn an_id_handed_to_another_element_or_class_is_a_reused_id() {
        let r = d(&[&wall(10, GA, "A")], &[&wall(10, GB, "B")]);
        assert_eq!((r.modified, r.reused), (1, 1));
        let r = d(
            &["#5=IFCCARTESIANPOINT((0.,0.,0.));"],
            &["#5=IFCDIRECTION((1.,0.,0.));"],
        );
        assert_eq!((r.modified, r.reused), (1, 1));
        // a point moved on its own id is an ordinary edit
        let r = d(
            &["#5=IFCCARTESIANPOINT((0.,0.,0.));"],
            &["#5=IFCCARTESIANPOINT((1.,0.,0.));"],
        );
        assert_eq!((r.modified, r.reused), (1, 0));
    }

    #[test]
    fn new_ids_at_or_below_the_old_top_are_counted() {
        // #3 was free below the top (#9); #12 is above it
        let r = d(
            &[
                "#1=IFCCARTESIANPOINT((0.,0.,0.));",
                "#9=IFCCARTESIANPOINT((1.,0.,0.));",
            ],
            &[
                "#1=IFCCARTESIANPOINT((0.,0.,0.));",
                "#3=IFCCARTESIANPOINT((2.,0.,0.));",
                "#9=IFCCARTESIANPOINT((1.,0.,0.));",
                "#12=IFCCARTESIANPOINT((3.,0.,0.));",
            ],
        );
        assert_eq!((r.added, r.added_below_top, r.top), (2, 1, 9));
    }

    #[test]
    fn a_renumbered_element_is_found_by_its_global_id() {
        // a writer that numbers afresh: the wall comes back as #20
        let r = d(
            &["#2=IFCLOCALPLACEMENT($,$);", &wall(10, GA, "A")],
            &["#2=IFCLOCALPLACEMENT($,$);", &wall(20, GA, "A")],
        );
        assert_eq!((r.added, r.removed, r.modified), (1, 1, 0));
        assert_eq!((r.elements_in_both, r.renumbered), (1, 1));
        assert_eq!(
            r.elements,
            vec![
                format!("+ IFCWALL 'A' ({GA})"),
                format!("− IFCWALL 'A' ({GA})")
            ]
        );
    }

    #[test]
    fn changes_are_counted_by_class_most_first() {
        let r = d(
            &[
                "#1=IFCCARTESIANPOINT((0.,0.,0.));",
                "#2=IFCDIRECTION((1.,0.,0.));",
            ],
            &[
                "#2=IFCDIRECTION((0.,1.,0.));",
                "#3=IFCCARTESIANPOINT((1.,0.,0.));",
                "#4=IFCCARTESIANPOINT((2.,0.,0.));",
            ],
        );
        assert_eq!(r.summary(), "+2 −1 ~1");
        assert_eq!(
            r.by_class,
            vec![
                ("IFCCARTESIANPOINT".to_string(), [2, 1, 0]),
                ("IFCDIRECTION".to_string(), [0, 0, 1]),
            ]
        );
    }

    #[test]
    fn only_global_id_shaped_first_values_mark_an_element() {
        let e = |s: &str| {
            parse(&file("t", &[s]))
                .unwrap()
                .entities
                .remove(&1)
                .unwrap()
        };
        assert_eq!(global_id(&e(&wall(1, GA, "A"))), Some(GA));
        // a property name is not a GlobalId: wrong length
        assert_eq!(
            global_id(&e(
                "#1=IFCPROPERTYSINGLEVALUE('LayerSetDirection',$,IFCLABEL('AXIS2'),$);"
            )),
            None
        );
        // 22 characters, but the first can't start a 128-bit GlobalId
        assert_eq!(
            global_id(&e("#1=IFCMATERIAL('Z234567890123456789012',$,$);")),
            None
        );
        assert_eq!(global_id(&e("#1=IFCCARTESIANPOINT((0.,0.,0.));")), None);
    }

    #[test]
    fn the_report_names_the_rules_and_the_elements() {
        let r = d(&[&wall(10, GA, "A")], &[&wall(20, GA, "A")]);
        let s = report(&r, 1);
        assert!(s.contains("**+1 −1 ~0**"), "{s}");
        assert!(
            s.contains("Rule 1, ids stay put: 1 of 1 objects with a GlobalId"),
            "{s}"
        );
        assert!(s.contains("| IFCWALL | 1 | 1 | 0 |"), "{s}");
        assert!(s.contains("… and 1 more"), "{s}");
    }
}
