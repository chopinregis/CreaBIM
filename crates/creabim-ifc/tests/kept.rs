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
    // this line has no pile or ramp kind, so both are carried and listed
    let mut kept = creabim_core::ifcdata::kept_types(first.model.ifc_data());
    kept.sort();
    assert_eq!(
        kept,
        vec![
            ("P1".to_string(), "IFCPILETYPE".to_string()),
            ("RAMP-A".to_string(), "IFCRAMPTYPE".to_string())
        ]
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

/// A type's shapes (its RepresentationMaps) and its profile set go back
/// as the file wrote them while what shapes it is as it came; changed,
/// they no longer fit it and are left out (CreaBIM #171).
#[test]
fn a_types_shapes_and_profile_set_come_back_while_its_shape_is_as_it_came() {
    use creabim_core::{ElementKind, TypeParams};
    let base = fixture("bench/carried-data.ifc");
    let more = "#9010=IFCCARTESIANPOINT((0.,0.,0.));\n\
#9011=IFCAXIS2PLACEMENT3D(#9010,$,$);\n\
#9012=IFCDIRECTION((0.,0.,1.));\n\
#9013=IFCRECTANGLEPROFILEDEF(.AREA.,'leaf',$,0.9,0.05);\n\
#9014=IFCEXTRUDEDAREASOLID(#9013,#9011,#9012,2.1);\n\
#9015=IFCSHAPEREPRESENTATION(#9,'Body','SweptSolid',(#9014));\n\
#9016=IFCREPRESENTATIONMAP(#9011,#9015);\n\
#9001=IFCDOORTYPE('2CreaBIMTestDoorType01',$,'DT01',$,$,$,(#9016),$,$,.NOTDEFINED.,.NOTDEFINED.,$,$);\n\
#9020=IFCMATERIAL('Steel',$,$);\n\
#9021=IFCRECTANGLEPROFILEDEF(.AREA.,'200x200',$,0.2,0.2);\n\
#9022=IFCMATERIALPROFILE('C200',$,#9020,#9021,$,$);\n\
#9023=IFCMATERIALPROFILESET('C200 set',$,(#9022),$);\n\
#9024=IFCCOLUMNTYPE('1CreaBIMTestColumnTy01',$,'C1',$,$,$,$,$,$,.NOTDEFINED.);\n\
#9025=IFCRELASSOCIATESMATERIAL('0CreaBIMTestMaterial01',$,$,$,(#9024),#9023);\n";
    let at = base.rfind("ENDSEC;").unwrap();
    let src = format!("{}{more}{}", &base[..at], &base[at..]);
    // the type of this class and name in a written file
    let type_of = |f: &creabim_ifc::step_read::StepFile, class: &str, name: &str| -> u64 {
        *f.entities
            .iter()
            .find(|(_, e)| e.class == class && e.arg(2).as_str() == Some(name))
            .unwrap_or_else(|| panic!("no {class} {name}"))
            .0
    };
    // the classes of what a type's materials are, one per association
    let materials_of = |f: &creabim_ifc::step_read::StepFile, t: u64| -> Vec<String> {
        let mut v: Vec<String> = f
            .entities
            .values()
            .filter(|e| e.class == "IFCRELASSOCIATESMATERIAL" && e.arg(4).refs().any(|r| r == t))
            .filter_map(|e| f.get(e.arg(5).as_ref()?).map(|m| m.class.clone()))
            .collect();
        v.sort();
        v
    };
    let first = import_ifc(&src).unwrap();
    let once = export_ifc4(&first.model, &ExportOptions::default());
    let twice = export_ifc4(&import_ifc(&once).unwrap().model, &ExportOptions::default());
    for out in [&once, &twice] {
        let f = parse(out).unwrap();
        let door = f.get(type_of(&f, "IFCDOORTYPE", "DT01")).unwrap();
        let maps: Vec<u64> = door.arg(6).refs().collect();
        assert_eq!(maps.len(), 1, "the door type's shape went missing");
        let map = f.get(maps[0]).unwrap();
        assert_eq!(map.class, "IFCREPRESENTATIONMAP");
        let rep = f.get(map.arg(1).as_ref().unwrap()).unwrap();
        assert_eq!(rep.arg(2).as_str(), Some("SweptSolid"));
        // read back, the door type stays one door type, not an object too
        let doors = f
            .entities
            .values()
            .filter(|e| e.class == "IFCDOORTYPE")
            .count();
        assert_eq!(doors, 1, "the door type came back twice");
        let column = type_of(&f, "IFCCOLUMNTYPE", "C1");
        assert_eq!(materials_of(&f, column), vec!["IFCMATERIALPROFILESET"]);
        assert!(out.contains("IFCMATERIALPROFILESET('C200 set',"));
    }
    // a description edited: the shape still fits, and stays
    let m = first.model;
    let find = |m: &creabim_core::Model, name: &str| {
        m.iter()
            .find(|e| e.name == name && matches!(e.kind, ElementKind::ElementType(_)))
            .unwrap()
            .clone()
    };
    let edit = |m: creabim_core::Model, name: &str, f: &dyn Fn(&mut creabim_core::ElementType)| {
        let before = find(&m, name);
        let mut after = before.clone();
        if let ElementKind::ElementType(t) = &mut after.kind {
            f(t);
        }
        let mut doc = creabim_core::Document::from_model(m);
        doc.commit(creabim_core::Transaction::new("Edit").replace(before, after))
            .unwrap();
        doc.model().clone()
    };
    let named = edit(m.clone(), "DT01", &|t| t.description = "edited here".into());
    let named = edit(named, "C1", &|t| t.description = "edited too".into());
    let out = export_ifc4(&named, &ExportOptions::default());
    let f = parse(&out).unwrap();
    let door = f.get(type_of(&f, "IFCDOORTYPE", "DT01")).unwrap();
    assert_eq!(
        door.arg(6).refs().count(),
        1,
        "renamed, the door lost its shape"
    );
    assert_eq!(
        materials_of(&f, type_of(&f, "IFCCOLUMNTYPE", "C1")),
        vec!["IFCMATERIALPROFILESET"]
    );
    // made wider, or of no material: the file's shape and profile no
    // longer fit, and CreaBIM's own word stands
    let reshaped = edit(m, "DT01", &|t| {
        if let TypeParams::Door(o) = &mut t.params {
            o.width += 0.1;
        }
    });
    let reshaped = edit(reshaped, "C1", &|t| {
        if let TypeParams::Column(c) = &mut t.params {
            c.material = None;
        }
    });
    let out = export_ifc4(&reshaped, &ExportOptions::default());
    let f = parse(&out).unwrap();
    let door = f.get(type_of(&f, "IFCDOORTYPE", "DT01")).unwrap();
    assert_eq!(
        door.arg(6).refs().count(),
        0,
        "the old shape went on a wider door"
    );
    assert!(
        materials_of(&f, type_of(&f, "IFCCOLUMNTYPE", "C1")).is_empty(),
        "the old profile set went on a changed column type"
    );
    // (CreaBIM's own material keeps the set's name)
    assert!(!out.contains("IFCMATERIALPROFILESET('C200 set'"));
}

/// The bench file with `more` records added.
fn bench_with(more: &str) -> String {
    let base = fixture("bench/carried-data.ifc");
    let at = base.rfind("ENDSEC;").unwrap();
    format!("{}{more}{}", &base[..at], &base[at..])
}

/// A door type of this GlobalId whose shape is one drawn line, its records
/// numbered from `n`.
fn drawn_door_type(n: u64, guid: &str, name: &str) -> String {
    format!(
        "#{n}=IFCCARTESIANPOINT((0.,0.,0.));\n\
#{}=IFCAXIS2PLACEMENT3D(#{n},$,$);\n\
#{}=IFCCARTESIANPOINTLIST2D(((0.,0.),(900.,0.),(900.,{n}.)));\n\
#{}=IFCINDEXEDPOLYCURVE(#{},(IFCLINEINDEX((1,2,3,1))),$);\n\
#{}=IFCSHAPEREPRESENTATION(#9,'Body','Curve2D',(#{}));\n\
#{}=IFCREPRESENTATIONMAP(#{},#{});\n\
#{}=IFCDOORTYPE('{guid}',$,'{name}',$,$,$,(#{}),$,$,.NOTDEFINED.,.NOTDEFINED.,$,$);\n",
        n + 1,
        n + 2,
        n + 3,
        n + 2,
        n + 4,
        n + 3,
        n + 5,
        n + 1,
        n + 4,
        n + 6,
        n + 5,
    )
}

/// The numbers of a curve's line stay a list in their own brackets, as IFC
/// writes them: without, a checker calls the file invalid (#171).
#[test]
fn a_drawn_types_line_keeps_its_brackets() {
    let src = bench_with(&drawn_door_type(9001, "2CreaBIMTestDoorType01", "DT01"));
    let once = export_ifc4(&import_ifc(&src).unwrap().model, &ExportOptions::default());
    let twice = export_ifc4(&import_ifc(&once).unwrap().model, &ExportOptions::default());
    for out in [&once, &twice] {
        assert!(out.contains("(IFCLINEINDEX((1,2,3,1)))"), "brackets lost");
    }
}

/// A type CreaBIM has no kind for keeps its material: nothing uses it, but
/// it goes back with what the file gave it (#171).
#[test]
fn a_type_of_no_kind_keeps_its_material() {
    let src = bench_with(
        "#9001=IFCRAMPTYPE('2CreaBIMTestRampType01',$,'RAMP-A',$,$,$,$,$,$,.NOTDEFINED.);\n\
#9002=IFCMATERIAL('Ramp concrete',$,$);\n\
#9003=IFCMATERIALLAYER(#9002,200.,$,$,$,$,$);\n\
#9004=IFCMATERIALLAYERSET((#9003),'Ramp set',$);\n\
#9005=IFCRELASSOCIATESMATERIAL('0CreaBIMTestMaterial01',$,$,$,(#9001),#9004);\n",
    );
    let once = export_ifc4(&import_ifc(&src).unwrap().model, &ExportOptions::default());
    let twice = export_ifc4(&import_ifc(&once).unwrap().model, &ExportOptions::default());
    for out in [&once, &twice] {
        let f = parse(out).unwrap();
        let ramps: Vec<u64> = f
            .entities
            .iter()
            .filter(|(_, e)| e.class == "IFCRAMPTYPE")
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(ramps.len(), 1, "one ramp type");
        let sets: Vec<_> = f
            .entities
            .values()
            .filter(|e| e.class == "IFCRELASSOCIATESMATERIAL")
            .filter(|e| e.arg(4).refs().any(|r| r == ramps[0]))
            .filter_map(|e| f.get(e.arg(5).as_ref()?))
            .collect();
        assert_eq!(sets.len(), 1, "the ramp type's material went missing");
        assert_eq!(sets[0].class, "IFCMATERIALLAYERSET");
        assert_eq!(sets[0].arg(1).as_str(), Some("Ramp set"));
        let layer = f.get(sets[0].arg(0).refs().next().unwrap()).unwrap();
        assert!((layer.arg(1).as_f64().unwrap() - 200.0).abs() < 1e-6);
        let material = f.get(layer.arg(0).as_ref().unwrap()).unwrap();
        assert_eq!(material.arg(0).as_str(), Some("Ramp concrete"));
        // the set once: not an assembly of CreaBIM's as well, or every
        // round trip adds another
        let named = f
            .entities
            .values()
            .filter(|e| e.class == "IFCMATERIALLAYERSET")
            .filter(|e| e.arg(1).as_str().is_some_and(|n| n.starts_with("Ramp set")))
            .count();
        assert_eq!(named, 1, "the ramp type's layer set was written twice");
    }
}

/// A file read and written with no edits is the same file every time, its
/// records in the same order, so a comparison shows only real changes.
#[test]
fn a_file_goes_out_in_the_same_order_every_time() {
    let guids = [
        "2CreaBIMTestDoorType01",
        "1CreaBIMTestDoorType01",
        "3CreaBIMTestDoorType01",
        "0CreaBIMTestDoorType01",
    ];
    let mut more = String::new();
    for (i, g) in guids.iter().enumerate() {
        more += &drawn_door_type(9001 + 10 * i as u64, g, &format!("DT0{i}"));
    }
    // and four property sets on one wall, each given on its own
    for i in 0..4 {
        let n = 9101 + 10 * i;
        more += &format!(
            "#{n}=IFCPROPERTYSINGLEVALUE('P{i}',$,IFCLABEL('v'),$);\n\
#{}=IFCPROPERTYSET('0SetsInOrder000000000{i}',$,'Own_{i}',$,(#{n}));\n\
#{}=IFCRELDEFINESBYPROPERTIES('0RelsInOrder000000000{i}',$,$,$,(#40),#{});\n",
            n + 1,
            n + 2,
            n + 1
        );
    }
    let src = bench_with(&more);
    let write = || {
        let out = export_ifc4(&import_ifc(&src).unwrap().model, &ExportOptions::default());
        // the header's date aside
        let data = out.find("DATA;").unwrap();
        out[data..].to_string()
    };
    let first = write();
    assert!(first.contains("'Own_3'") && first.matches("IFCLINEINDEX").count() == 4);
    for _ in 0..7 {
        let again = write();
        let moved = first.lines().zip(again.lines()).find(|(a, b)| a != b);
        assert_eq!(moved, None, "a record moved");
        assert_eq!(first.len(), again.len());
    }
}
