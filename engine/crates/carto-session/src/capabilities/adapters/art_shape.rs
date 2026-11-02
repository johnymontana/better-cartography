//! Parametric shape operations for controlled dispatch (#871).
use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

fn add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.str("page_id")?;
    let record = s.add_shape(&page, a.get("spec")?)?;
    Ok(Reply::value(
        result_json(&record)?,
        format!("Added “{}”", record.node.name),
    ))
}

fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    Ok(Reply::value(
        s.set_shape(&id, a.get("geometry")?)?,
        "Shape geometry checked",
    ))
}

fn expand(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    Ok(Reply::value(s.expand_shape(&id)?, "Expanded shape to path"))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.shape.add", add),
    ("art.shape.set", set),
    ("art.shape.expand", expand),
];

#[cfg(test)]
mod tests {
    use crate::{InvokeRequest, Outcome, PageSpec, Session};
    use serde_json::{Value, json};

    #[test]
    fn controlled_parametric_shape_edits_preserve_identity_and_history() {
        let mut s = Session::new("Shapes");
        let page = s
            .add_page(serde_json::from_value::<PageSpec>(json!({"size_pt":[200.,150.]})).unwrap())
            .unwrap()
            .id;
        let invoke =
            |s: &mut Session, id: &str, args: Value| match s.invoke(InvokeRequest::new(id, args)) {
                Outcome::Success { result, .. } => result,
                other => panic!("{other:?}"),
            };
        let ellipse = json!({"type":"ellipse","w":40,"h":40});
        let record = invoke(
            &mut s,
            "art.shape.add",
            json!({"page_id":page,"spec":{"at_pt":[10,10],"geometry":ellipse,"fill":"#00aadd"}}),
        );
        let art_id = record["node"]["id"].as_str().unwrap();
        let geometries =
            |s: &Session| serde_json::to_value(s.art_get(art_id).unwrap().node.kind).unwrap();
        let before = s.revision();
        let set = json!({"art_id":art_id,"geometry":{"type":"ellipse","w":80,"h":40}});
        assert_eq!(invoke(&mut s, "art.shape.set", set.clone()), true);
        assert!(matches!(
            s.invoke(InvokeRequest::new("art.shape.set", set)),
            Outcome::Unchanged { revision } if revision == before + 1
        ));
        assert_eq!(s.revision(), before + 1);
        let mut stale = InvokeRequest::new("art.shape.expand", json!({"art_id":art_id}));
        stale.expected_revision = Some(before);
        assert!(matches!(s.invoke(stale), Outcome::StaleRevision { .. }));
        assert_eq!(geometries(&s)["type"], "ellipse");
        assert_eq!(
            invoke(&mut s, "art.shape.expand", json!({"art_id":art_id})),
            true
        );
        assert_eq!(geometries(&s)["type"], "path");
        s.undo().unwrap().unwrap();
        assert_eq!(geometries(&s)["w"], 80.);
        s.undo().unwrap().unwrap();
        assert_eq!(geometries(&s)["w"], 40.);
    }
}
