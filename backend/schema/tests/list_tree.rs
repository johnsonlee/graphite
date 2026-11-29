use graphite_schema::{
    decode_item, decode_record, encode_record, Definition, FactRecord, RecordRef, RecordValidator,
    ReferenceResolver, Registry, TreeToken, Value, ValueType, MAX_LIST_TREE_DEPTH,
};
use std::collections::BTreeMap;

struct Targets(Option<RecordRef>);

impl ReferenceResolver for Targets {
    fn has_record(&self, reference: &RecordRef) -> bool {
        self.0.as_ref() == Some(reference)
    }

    fn has_node(&self, scope: &str, id: u32) -> bool {
        scope == "base" && id == 7
    }
}

fn golden() -> (Definition, FactRecord, FactRecord) {
    let mut items = include_str!("fixtures/list_tree_producer.jsonl").lines();
    (
        decode_item(items.next().unwrap().as_bytes()).unwrap(),
        decode_record(items.next().unwrap().as_bytes()).unwrap(),
        decode_record(items.next().unwrap().as_bytes()).unwrap(),
    )
}

fn leaf(variant: &str, value: Value) -> TreeToken {
    TreeToken::Leaf {
        variant: variant.to_owned(),
        value,
    }
}

fn with_data(template: &FactRecord, tokens: Vec<TreeToken>) -> FactRecord {
    let mut item = template.clone();
    item.roles.insert("data".into(), Value::ListTree(tokens));
    item
}

#[test]
fn mixed_leaf_types_named_branches_and_refs_match_the_shared_producer_fixture() {
    let (definition, record, invalid) = golden();
    let registry = Registry::new([definition]).unwrap();
    let present = Targets(Some(record.reference.clone()));
    registry.validate_record(&record, &present).unwrap();
    assert!(registry.validate_record(&record, &Targets(None)).is_err());
    assert!(registry.validate_structure(&invalid).is_err());
    assert_eq!(
        decode_record(&encode_record(&record).unwrap()).unwrap(),
        record
    );
    assert!(decode_item::<TreeToken>(br#"{"op":"begin_list","value":0}"#).is_err());
    assert!(decode_item::<TreeToken>(br#"{"op":"unknown"}"#).is_err());
    assert!(decode_item::<TreeToken>(
        br#"{"op":"leaf","variant":"x","value":{"kind":"unrecognized"}}"#
    )
    .is_err());
}

#[test]
fn single_root_and_logical_depth_are_bounded_without_expanding_json_depth() {
    let (definition, template, _) = golden();
    let registry = Registry::new([definition]).unwrap();
    let value = leaf("null", Value::Null);
    let nested = |depth| {
        let mut tokens = vec![TreeToken::BeginList; depth];
        tokens.push(value.clone());
        tokens.extend(vec![TreeToken::EndList; depth]);
        with_data(&template, tokens)
    };
    for record in [
        nested(0),
        nested(MAX_LIST_TREE_DEPTH),
        with_data(&template, vec![TreeToken::BeginList, TreeToken::EndList]),
    ] {
        registry.validate_structure(&record).unwrap();
        assert_eq!(
            decode_record(&encode_record(&record).unwrap()).unwrap(),
            record
        );
    }
    for record in [
        nested(MAX_LIST_TREE_DEPTH + 1),
        with_data(&template, vec![]),
        with_data(&template, vec![TreeToken::BeginList]),
        with_data(&template, vec![TreeToken::EndList]),
        with_data(&template, vec![value.clone(), value]),
        with_data(&template, vec![TreeToken::BeginList; 65_537]),
    ] {
        assert!(registry.validate_structure(&record).is_err());
        assert!(encode_record(&record).is_err());
    }
}

#[test]
fn identity_preserves_token_order_and_variant_name_but_normalizes_each_leaf() {
    let (mut definition, template, _) = golden();
    let bag = ValueType::List {
        element: Box::new(ValueType::I32),
        ordered: false,
        allow_duplicates: true,
    };
    let variants = BTreeMap::from([("bag".into(), bag.clone()), ("alternate".into(), bag)]);
    definition.roles.get_mut("data").unwrap().value_type = ValueType::ListTree { variants };
    definition.identity.push("data".into());
    let registry = Registry::new([definition]).unwrap();
    let numbers = |tag, values: &[i32]| {
        leaf(
            tag,
            Value::List(values.iter().copied().map(Value::I32).collect()),
        )
    };
    let key = |tokens| {
        registry
            .identity_values(&with_data(&template, tokens))
            .unwrap()
    };
    let first = numbers("bag", &[1, 2, 1]);
    let equal = numbers("bag", &[2, 1, 1]);
    let other = numbers("alternate", &[2, 1, 1]);
    assert_eq!(key(vec![first.clone()]), key(vec![equal]));
    assert_ne!(key(vec![first.clone()]), key(vec![other.clone()]));
    assert_ne!(
        key(vec![
            TreeToken::BeginList,
            first.clone(),
            other.clone(),
            TreeToken::EndList
        ]),
        key(vec![TreeToken::BeginList, other, first, TreeToken::EndList])
    );
}

#[test]
fn raw_json_depth_is_checked_on_encode_as_well_as_decode() {
    let (_, template, _) = golden();
    let nested = |value| {
        let mut record = template.clone();
        let root = (0..31).fold(value, |child, _| Value::ListTree(vec![leaf("data", child)]));
        record.roles.insert("data".into(), root);
        record
    };
    let valid = nested(Value::Null);
    assert_eq!(
        decode_record(&encode_record(&valid).unwrap()).unwrap(),
        valid
    );
    let invalid = nested(Value::RecordRef(template.reference.clone()));
    assert!(encode_record(&invalid).is_err());
    assert!(decode_record(&serde_json::to_vec(&invalid).unwrap()).is_err());
}
