//! The relationships and objects CreaBIM doesn't model go back out (owner
//! 2026-11-23, "Go ahead" on the side record): types, assemblies, openings,
//! material sets, drawings, sheets and documents. And CreaBIM's own
//! quantities and design options go out too.

use creabim_ifc::census::Census;
use creabim_ifc::step_read::parse;
use creabim_ifc::{export_ifc4, import_ifc, ExportOptions};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("{}/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn kept(src: &str, out: &str, measure: &str) -> (usize, usize) {
    let a = Census::of(&parse(src).unwrap());
    let b = Census::of(&parse(out).unwrap());
    let m = a
        .compare(&b)
        .into_iter()
        .find(|m| m.name == measure)
        .unwrap_or_else(|| panic!("no measure {measure}"));
    (m.kept, m.source)
}

#[test]
fn drawings_sheets_and_documents_come_back() {
    let src = fixture("bench/carried-data.ifc");
    let r = import_ifc(&src).unwrap();
    let out = export_ifc4(&r.model, &ExportOptions::default());
    for measure in [
        "Bonsai drawings",
        "Bonsai sheets",
        "document records",
        "documents on objects",
        "type of each object",
    ] {
        let (k, n) = kept(&src, &out, measure);
        assert!(n > 0, "{measure}: the fixture has some");
        assert_eq!(k, n, "{measure}: {k} of {n} came back");
    }
    // and the project keeps its GlobalId, which the sheet hangs off
    let project = src.lines().find(|l| l.contains("=IFCPROJECT(")).unwrap();
    let guid = &project[project.find('\'').unwrap()..][..24];
    assert!(
        out.lines()
            .any(|l| l.contains("=IFCPROJECT(") && l.contains(guid)),
        "{guid}"
    );
}

#[test]
fn the_structure_of_a_bonsai_file_survives_a_round_trip() {
    let src = fixture("thirdparty/bonsai-basic.ifc");
    let r = import_ifc(&src).unwrap();
    let out = export_ifc4(&r.model, &ExportOptions::default());
    // every body here is a mesh mapped from a type: the types come back
    let (k, n) = kept(&src, &out, "type of each object");
    assert_eq!(k, n, "types: {k} of {n}");
    // the file reads again as it was
    import_ifc(&out).expect("the written file reads");
}

#[test]
fn a_mesh_keeps_its_layer_set_and_a_native_wall_keeps_creabims() {
    let src = fixture("bench/carried-data.ifc");
    let r = import_ifc(&src).unwrap();
    let data = r.model.ifc_data();
    // every kept material relationship names the model's objects by id
    for rel in data
        .rels
        .iter()
        .filter(|r| r.class == "IFCRELASSOCIATESMATERIAL")
    {
        assert!(!rel.related.is_empty());
    }
    let out = export_ifc4(&r.model, &ExportOptions::default());
    // no element is given two materials
    let f = parse(&out).unwrap();
    let mut seen = std::collections::HashMap::<u64, usize>::new();
    for e in f
        .entities
        .values()
        .filter(|e| e.is("IFCRELASSOCIATESMATERIAL"))
    {
        for o in e.arg(4).refs() {
            *seen.entry(o).or_default() += 1;
        }
    }
    let twice: Vec<_> = seen.iter().filter(|(_, n)| **n > 1).collect();
    assert!(twice.is_empty(), "given two materials: {twice:?}");
}

#[test]
fn creabims_quantities_and_options_go_out() {
    use creabim_core::{phases, Document};
    let mut doc = Document::from_model(creabim_core::sample::sample_house());
    let tx = phases::start(doc.model(), false).unwrap();
    doc.commit(tx).unwrap();
    let wall = doc
        .model()
        .iter()
        .find(|e| matches!(e.kind, creabim_core::ElementKind::Wall(_)))
        .unwrap()
        .id;
    let (tx, [first, _]) = phases::add_question(doc.model(), "Roof").expect("a question");
    doc.commit(tx).unwrap();
    let q = phases::questions(doc.model())[0].clone();
    let name = q
        .options
        .iter()
        .find(|o| o.id == first)
        .unwrap()
        .name
        .clone();
    doc.edit(wall, "In the first option", |e| {
        e.phase.option = Some(first)
    })
    .unwrap();
    let out = export_ifc4(doc.model(), &ExportOptions::default());
    assert!(out.contains("'Qto_WallBaseQuantities'"));
    assert!(out.contains("IFCQUANTITYLENGTH('Height'"));
    // the option holding the wall goes out as a group of that name
    let quoted = format!("'{name}'");
    let group = out
        .lines()
        .find(|l| l.contains("IFCGROUP(") && l.contains(&quoted))
        .expect("the option's group");
    assert!(group.contains("'CreaBIM option'"));
    let n = group.split('=').next().unwrap();
    let wall_ref = out
        .lines()
        .find(|l| l.contains(&format!("IFCWALL('{}'", wall.ifc_guid())))
        .unwrap()
        .split('=')
        .next()
        .unwrap()
        .to_string();
    assert!(out.lines().any(|l| l.contains("IFCRELASSIGNSTOGROUP")
        && l.ends_with(&format!(",{n});"))
        && l.contains(&wall_ref)));
    // the same GlobalId each time
    let again = export_ifc4(doc.model(), &ExportOptions::default());
    let gid = |s: &str| {
        s.lines()
            .find(|l| l.contains("IFCGROUP(") && l.contains(&quoted))
            .unwrap()
            .split('\'')
            .nth(1)
            .unwrap()
            .to_string()
    };
    assert_eq!(gid(&out), gid(&again));
}

/// CreaBIM #175: a material the file associates directly with what
/// CreaBIM keeps as a mesh is the CreaBIM material made from it. Renamed
/// in CreaBIM, the mesh's link goes with the new name, and the old name
/// is not written again as a second material.
#[test]
fn a_renamed_material_reaches_what_kept_its_link() {
    for name in ["bench/carried-data.ifc", "thirdparty/web-ifc-example.ifc"] {
        let src = fixture(name);
        let m = import_ifc(&src).unwrap().model;
        let mats: Vec<creabim_core::Element> = m
            .iter()
            .filter(|e| matches!(e.kind, creabim_core::ElementKind::Material(_)))
            .cloned()
            .collect();
        assert!(!mats.is_empty(), "{name}: has materials");
        let mut tx = creabim_core::Transaction::new("Rename");
        for e in &mats {
            let mut after = e.clone();
            after.name = format!("{} RENAMED", e.name);
            tx = tx.replace(e.clone(), after);
        }
        let mut doc = creabim_core::Document::from_model(m);
        doc.commit(tx).unwrap();
        let out = export_ifc4(doc.model(), &ExportOptions::default());
        let f = parse(&out).unwrap();
        let written: Vec<String> = f
            .entities
            .values()
            .filter(|e| e.is("IFCMATERIAL"))
            .filter_map(|e| e.arg(0).as_str().map(str::to_string))
            .collect();
        for e in &mats {
            assert!(
                !written.contains(&e.name),
                "{name}: the old name {:?} went out again: {written:?}",
                e.name
            );
        }
        let mut names = written.clone();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), written.len(), "{name}: one record a name");
        // and every material association still names a material
        for e in f
            .entities
            .values()
            .filter(|e| e.is("IFCRELASSOCIATESMATERIAL"))
        {
            assert!(
                e.arg(5).as_ref().is_some(),
                "{name}: an association lost its material"
            );
        }
    }
}

/// CreaBIM #172: the file's drawing set-up comes back. Every context the
/// export doesn't write itself (Bonsai's Plan context and its views, the
/// Model context's Annotation, Box and Profile views) goes out as it came,
/// the Plan context on the project; and the file's annotation types
/// (IfcTypeProduct) with their EPset_Annotation. Twice the same.
#[test]
fn the_files_contexts_and_annotation_types_come_back() {
    let base = fixture("thirdparty/bonsai-basic.ifc");
    let extra = "#900001=IFCCARTESIANPOINT((0.,0.,0.));\n\
        #900002=IFCAXIS2PLACEMENT3D(#900001,$,$);\n\
        #900003=IFCGEOMETRICREPRESENTATIONCONTEXT($,'Plan',2,1.E-05,#900002,$);\n\
        #900004=IFCGEOMETRICREPRESENTATIONSUBCONTEXT('Annotation','Plan',*,*,*,*,#900003,$,.PLAN_VIEW.,$);\n\
        #900005=IFCPROPERTYSINGLEVALUE('Classes',$,IFCLABEL('IfcAnnotation'),$);\n\
        #900006=IFCPROPERTYSET('0aaaaaaaaaaaaaaaaaaaa1',$,'EPset_Annotation',$,(#900005));\n\
        #900007=IFCTYPEPRODUCT('0aaaaaaaaaaaaaaaaaaaa2',$,'SETOUT-POINT',$,'IfcAnnotation/SYMBOL',(#900006),$,$);\n";
    let at = base.rfind("ENDSEC;").unwrap();
    let src = format!("{}{extra}{}", &base[..at], &base[at..]);
    // the file's subcontexts, as identifier, parent type and view
    let views = |text: &str| -> Vec<String> {
        let f = parse(text).unwrap();
        let mut v: Vec<String> = f
            .entities
            .values()
            .filter(|e| e.is("IFCGEOMETRICREPRESENTATIONSUBCONTEXT"))
            .map(|e| {
                format!(
                    "{} {} {}",
                    e.arg(0).as_str().unwrap_or(""),
                    e.arg(1).as_str().unwrap_or(""),
                    e.arg(8).as_enum().unwrap_or("")
                )
            })
            .collect();
        v.sort();
        v
    };
    let once = export_ifc4(&import_ifc(&src).unwrap().model, &ExportOptions::default());
    let twice = export_ifc4(&import_ifc(&once).unwrap().model, &ExportOptions::default());
    for v in views(&src) {
        assert!(
            views(&once).contains(&v),
            "lost the context {v}: {:?}",
            views(&once)
        );
    }
    assert_eq!(views(&once), views(&twice), "the same the second time");
    for out in [&once, &twice] {
        let f = parse(out).unwrap();
        let plan = f
            .entities
            .iter()
            .find(|(_, e)| {
                e.is("IFCGEOMETRICREPRESENTATIONCONTEXT") && e.arg(1).as_str() == Some("Plan")
            })
            .map(|(id, _)| *id)
            .expect("the Plan context");
        let project = f.entities.values().find(|e| e.is("IFCPROJECT")).unwrap();
        assert!(
            project.arg(7).refs().any(|r| r == plan),
            "the project lists the Plan context"
        );
        let t = f
            .entities
            .values()
            .find(|e| e.is("IFCTYPEPRODUCT") && e.arg(2).as_str() == Some("SETOUT-POINT"))
            .expect("the annotation type");
        assert_eq!(t.arg(4).as_str(), Some("IfcAnnotation/SYMBOL"));
        let set = t
            .arg(5)
            .refs()
            .next()
            .and_then(|r| f.get(r))
            .expect("its property set");
        assert_eq!(set.arg(2).as_str(), Some("EPset_Annotation"));
        assert_eq!(
            f.entities
                .values()
                .filter(|e| e.is("IFCTYPEPRODUCT"))
                .count(),
            1,
            "written once"
        );
    }
}

/// An element keeps the values the file gave its own entity that CreaBIM
/// doesn't model (#177, decision 6): Description, ObjectType, predefined
/// type, a door's operation and a window's partitioning; on a save, and
/// on a second one. Where CreaBIM has a value of its own, its own goes.
#[test]
fn an_elements_own_ifc_values_come_back() {
    let base = fixture("bench/carried-data.ifc");
    let src = base
        .replace(
            "#93=IFCDOOR('09dLZhwgnA$QfN_VNyaGxH',$,'Door',$,$,#178,#167,$,2100.,900.,$,$,$);",
            "#93=IFCDOOR('09dLZhwgnA$QfN_VNyaGxH',$,'Door','test description','TRANSOM',#178,#167,$,2100.,900.,.USERDEFINED.,$,'tesstasdgas');",
        )
        .replace(
            "#202=IFCWINDOW('1F8vHqnJL9ze$uyBv559VD',$,'Window',$,$,#257,#246,$,1200.,1200.,$,$,$);",
            "#202=IFCWINDOW('1F8vHqnJL9ze$uyBv559VD',$,'Window','a window note','W-07',#257,#246,$,1200.,1200.,.WINDOW.,.DOUBLE_PANEL_VERTICAL.,$);",
        )
        .replace(
            "#40=IFCWALL('3EXGwky699HxiezecZevWt',$,'Wall A',$,$,#69,#56,$,$);",
            "#40=IFCWALL('3EXGwky699HxiezecZevWt',$,'Wall A','outer leaf','Party',#69,#56,$,$);",
        );
    assert_ne!(src, base);
    // the entity's line as written, from its class on
    let row = |text: &str, class: &str, name: &str| -> String {
        text.lines()
            .filter_map(|l| l.split_once('=').map(|(_, r)| r))
            .find(|r| r.starts_with(&format!("{class}(")) && r.contains(&format!(",'{name}',")))
            .unwrap_or_else(|| panic!("no {class} {name}"))
            .to_string()
    };
    let first = import_ifc(&src).unwrap();
    // a drawn door keeps the file's own words, not the types CreaBIM writes
    let door = first
        .model
        .ifc_data()
        .get("09dLZhwgnA$QfN_VNyaGxH")
        .unwrap();
    assert_eq!(
        door.attrs
            .get("UserDefinedOperationType")
            .map(String::as_str),
        Some("'tesstasdgas'"),
        "{door:?}"
    );
    assert!(!door.attrs.contains_key("PredefinedType"), "{door:?}");
    let once = export_ifc4(&first.model, &ExportOptions::default());
    let second = import_ifc(&once).unwrap();
    // read back, CreaBIM's own .STANDARD. is not taken for the file's
    let wall = second
        .model
        .ifc_data()
        .get("3EXGwky699HxiezecZevWt")
        .unwrap();
    assert!(!wall.attrs.contains_key("PredefinedType"), "{wall:?}");
    let twice = export_ifc4(&second.model, &ExportOptions::default());
    for out in [&once, &twice] {
        // the file's Description and ObjectType, which CreaBIM leaves unset
        let door = row(out, "IFCDOOR", "Door");
        assert!(
            door.contains(",'Door','test description','TRANSOM',"),
            "{door}"
        );
        let window = row(out, "IFCWINDOW", "Window");
        assert!(
            window.contains(",'Window','a window note','W-07',"),
            "{window}"
        );
        let wall = row(out, "IFCWALL", "Wall A");
        assert!(wall.contains(",'Wall A','outer leaf','Party',"), "{wall}");
        // drawn ones here: CreaBIM's own type and swing stand
        assert!(door.ends_with(",.DOOR.,.SINGLE_SWING_LEFT.,$);"), "{door}");
        assert!(window.ends_with(",.WINDOW.,.SINGLE_PANEL.,$);"), "{window}");
        assert!(wall.ends_with(",.STANDARD.);"), "{wall}");
    }
}

/// A type read from a file goes back as the file wrote it while it is
/// not edited: its class and its own values, NOTDEFINED among them (#171,
/// decision 8); once edited, CreaBIM's values stand and the file's fill
/// only what CreaBIM leaves unset (decision 9). A type CreaBIM has no kind
/// for is carried through and listed (decision 10).
#[test]
fn a_types_class_and_values_come_back_as_the_file_wrote_them() {
    let base = fixture("bench/carried-data.ifc");
    let types = "#9001=IFCDOORTYPE('2CreaBIMTestDoorType01',$,'DT01','a door type',$,$,$,'T1',$,.NOTDEFINED.,.NOTDEFINED.,$,$);\n\
#9002=IFCPILETYPE('2CreaBIMTestPileType01',$,'P1',$,$,$,$,$,$,.NOTDEFINED.);\n\
#9003=IFCRAMPTYPE('2CreaBIMTestRampType01',$,'RAMP-A',$,$,$,$,$,$,.NOTDEFINED.);\n";
    let at = base.rfind("ENDSEC;").unwrap();
    let src = format!("{}{types}{}", &base[..at], &base[at..]);
    // the entity's line as written, from its class on
    let row = |text: &str, class: &str, name: &str| -> String {
        text.lines()
            .filter_map(|l| l.split_once('=').map(|(_, r)| r))
            .find(|r| r.starts_with(&format!("{class}(")) && r.contains(&format!(",'{name}',")))
            .unwrap_or_else(|| panic!("no {class} {name}"))
            .to_string()
    };
    let first = import_ifc(&src).unwrap();
    assert_eq!(
        creabim_core::ifcdata::kept_types(first.model.ifc_data()),
        vec![("RAMP-A".to_string(), "IFCRAMPTYPE".to_string())]
    );
    let once = export_ifc4(&first.model, &ExportOptions::default());
    let twice = export_ifc4(&import_ifc(&once).unwrap().model, &ExportOptions::default());
    for out in [&once, &twice] {
        let door = row(out, "IFCDOORTYPE", "DT01");
        assert!(door.contains(",'DT01','a door type',$,"), "{door}");
        assert!(
            door.ends_with(",'T1',$,.NOTDEFINED.,.NOTDEFINED.,$,$);"),
            "{door}"
        );
        let pile = row(out, "IFCPILETYPE", "P1");
        assert!(pile.ends_with(",.NOTDEFINED.);"), "{pile}");
        assert!(
            !out.contains("IFCFOOTINGTYPE('2CreaBIMTestPileType01'"),
            "the pile type went out as a footing type"
        );
        let wall = row(out, "IFCWALLTYPE", "Concrete 250");
        assert!(wall.ends_with(",.NOTDEFINED.);"), "{wall}");
        assert!(
            out.contains("IFCRAMPTYPE('2CreaBIMTestRampType01',$,'RAMP-A',"),
            "the ramp type went missing"
        );
    }
    // edited, the door type's own values are CreaBIM's; the tag it
    // leaves unset is still the file's
    let m = first.model;
    let door = m
        .iter()
        .find(|e| e.name == "DT01" && matches!(e.kind, creabim_core::ElementKind::ElementType(_)))
        .unwrap()
        .clone();
    let mut after = door.clone();
    if let creabim_core::ElementKind::ElementType(t) = &mut after.kind {
        t.description = "edited here".into();
    }
    let mut doc = creabim_core::Document::from_model(m);
    doc.commit(creabim_core::Transaction::new("Edit").replace(door, after))
        .unwrap();
    let out = export_ifc4(doc.model(), &ExportOptions::default());
    let edited = row(&out, "IFCDOORTYPE", "DT01");
    assert!(edited.contains(",'DT01','edited here',"), "{edited}");
    assert!(edited.contains(",'T1',"), "{edited}");
    assert!(!edited.contains(".NOTDEFINED.,.NOTDEFINED."), "{edited}");
}
