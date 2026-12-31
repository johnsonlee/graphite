// Test-only oracle. Read expectations from the original unextended artifact.
use graphite_storage::fields::{FieldKey, GraphFields};
use graphite_storage::{container, manifest, EdgeFamily, Graph, GraphSource, NodeKind};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const BAG: FieldKey = FieldKey::new(2, 0, 65539);
fn incoming_bag(g: &Graph) -> Vec<u8> {
    let mut rows = BTreeMap::new();
    // Cross-check the JVM forward traversal with the inverse graph in reverse ID order.
    let ids: Vec<_> = g.all_ids().collect();
    for &dst in ids.iter().rev() {
        for edge in g
            .incoming(dst)
            .filter(|e| e.family() == EdgeFamily::DataFlow)
        {
            assert_eq!(edge.to, dst);
            let semantic = (edge.from, dst, edge.kind_name().unwrap());
            *rows.entry(semantic).or_insert(0u32) += 1;
        }
    }
    let mut bytes = Vec::new();
    bytes.extend(1u32.to_be_bytes());
    bytes.extend(u32::try_from(rows.len()).unwrap().to_be_bytes());
    for ((src, dst, name), multiplicity) in rows {
        bytes.extend(src.to_be_bytes());
        bytes.extend(dst.to_be_bytes());
        bytes.push(u8::try_from(name.len()).unwrap());
        bytes.extend(name.as_bytes());
        bytes.extend(multiplicity.to_be_bytes());
    }
    bytes
}

type Columns = BTreeMap<FieldKey, BTreeMap<u64, i32>>;
const fn key(family: u8, kind: u32) -> FieldKey {
    FieldKey::new(family, kind, 65538)
}
fn derive(g: &Graph) -> Columns {
    let mut calls = BTreeMap::new();
    for &id in g.ids_by_tag(12) {
        let NodeKind::CallSite { arguments, .. } = g.node(id).unwrap().kind else {
            panic!("wrong call-site tag")
        };
        assert!(calls
            .insert(id.into(), i32::try_from(arguments.len()).unwrap())
            .is_none());
    }
    let mut flows = BTreeMap::new();
    for id in g.all_ids() {
        for edge in g
            .outgoing(id)
            .filter(|e| e.family() == EdgeFamily::DataFlow)
        {
            assert_eq!(edge.from, id);
            assert!(id < 1 << 29 && edge.to < 1 << 29);
            let kind = match edge.kind_name().unwrap() {
                "ASSIGN" => 0,
                "PARAMETER_PASS" => 1,
                "RETURN_VALUE" => 2,
                "FIELD_STORE" => 3,
                "FIELD_LOAD" => 4,
                "ARRAY_STORE" => 5,
                "ARRAY_LOAD" => 6,
                "CAST" => 7,
                "PHI" => 8,
                other => panic!("unknown DataFlow kind {other}"),
            };
            let pair = (u64::from(id) << 33) | (u64::from(edge.to) << 4) | kind;
            *flows.entry(pair).or_insert(0i32) += 1;
        }
    }
    let count = |n: usize| i32::try_from(n).unwrap();
    BTreeMap::from([
        (key(1, 12), calls),
        (key(2, 0), flows),
        (key(3, 0), BTreeMap::from([(0, count(g.method_count()))])),
        (
            key(4, 1),
            BTreeMap::from([(0, count(g.declared_types().unwrap().field_count()))]),
        ),
        (
            key(5, 2),
            [1u8, 8, 12]
                .into_iter()
                .map(|t| (u64::from(t), count(g.ids_by_tag(t).len())))
                .collect(),
        ),
    ])
}
fn check(g: &Graph, expected: &Columns, logical: Option<&[u8]>) {
    assert_eq!(
        g.field_keys().collect::<BTreeSet<_>>(),
        expected
            .keys()
            .copied()
            .chain(logical.map(|_| BAG))
            .collect()
    );
    if let Some(semantic) = logical {
        let v = g.field(BAG).unwrap().unwrap();
        assert_eq!(v.wire_type(), 2);
        assert_eq!(v.bytes(), semantic);
        assert!(v.get_i32(0).is_err());
    }
    for (&k, rows) in expected {
        let field = g.field(k).unwrap().unwrap();
        assert_eq!(field.wire_type(), 1);
        assert_eq!(field.bytes().len(), rows.len() * 12);
        let (payloads, remainder) = field.bytes().as_chunks::<12>();
        assert!(remainder.is_empty());
        for ((&r, &v), payload) in rows.iter().zip(payloads) {
            assert_eq!(&payload[..8], &r.to_be_bytes());
            assert_eq!(&payload[8..], &v.to_be_bytes());
            assert_eq!(field.get_i32(r).unwrap(), Some(v));
        }
        assert_eq!(field.get_i32(i64::MAX as u64).unwrap(), None);
    }
}
fn opened(path: &Path) -> Graph {
    let src = GraphSource::open(path).unwrap();
    assert!(manifest::verify(&src).unwrap().is_empty());
    Graph::load(path).unwrap()
}
fn main() {
    let args: Vec<_> = std::env::args().collect();
    let names = std::fs::read_to_string(&args[1]).unwrap();
    assert_eq!(names.lines().count(), 64);
    assert_eq!(names.lines().collect::<BTreeSet<_>>().len(), 64);
    let packed = Path::new(&args[4]);
    std::fs::create_dir(packed).unwrap();
    let mut totals = BTreeMap::<FieldKey, usize>::new();
    for name in names.lines() {
        assert_eq!(Path::new(name).file_name().unwrap().to_str(), Some(name));
        let original = opened(&Path::new(&args[2]).join(name));
        let expected = derive(&original);
        let logical = incoming_bag(&original);
        let (&node, &argc) = expected[&key(1, 12)].first_key_value().unwrap();
        let (&flow, &count) = expected[&key(2, 0)].first_key_value().unwrap();
        let methods = expected[&key(3, 0)][&0];
        let fields = expected[&key(4, 1)][&0];
        let population = expected[&key(5, 2)][&12];
        println!("{name}\t{node}\t{argc}\t{flow}\t{count}\t{methods}\t{fields}\t{population}");
        check(&original, &Columns::new(), None);
        for state in ["plain", "added", "preserved"] {
            let path = Path::new(&args[3]).join(state).join(name);
            let graph = opened(&path);
            assert_eq!(graph.node_count(), original.node_count());
            assert_eq!(graph.edge_count(), original.edge_count());
            assert_eq!(derive(&graph), expected);
            assert_eq!(incoming_bag(&graph), logical);
            if state == "plain" {
                check(&graph, &Columns::new(), None)
            } else {
                check(&graph, &expected, Some(&logical))
            }
        }
        let path = packed.join(format!("{name}.graphite"));
        container::pack(&Path::new(&args[3]).join("preserved").join(name), &path).unwrap();
        let archive = graphite_storage::Container::open(&path).unwrap();
        assert!(archive.verify().unwrap().ok());
        let saved = opened(&path);
        assert_eq!(derive(&saved), expected);
        assert_eq!(incoming_bag(&saved), logical);
        check(&saved, &expected, Some(&logical));
        let flows = &expected[&key(2, 0)];
        let mut duplicates = 0usize;
        let mut siblings = 0usize;
        let mut reversed = 0usize;
        let mut previous = None;
        for (&flow, &count) in flows {
            let source = flow >> 33;
            let dest = (flow >> 4) & 0x1fff_ffff;
            if count > 1 {
                duplicates += 1;
            }
            if previous == Some(flow >> 4) {
                siblings += 1;
            }
            previous = Some(flow >> 4);
            if source < dest && flows.contains_key(&((dest << 33) | (source << 4) | (flow & 15))) {
                reversed += 1;
            }
        }
        eprintln!("{name}: duplicate tuples {duplicates}, extra kinds {siblings}, reverse pairs {reversed}");
        for (k, r) in expected {
            *totals.entry(k).or_default() += r.len();
        }
    }
    assert_eq!(totals.len(), 5);
    eprintln!("checked 64 graphs in each state, rows {totals:?}");
}
