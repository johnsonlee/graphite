//! The JVM producer test compares its public FactWire output with these same JSON items.
//! This reader does not use generated JVM types or the JVM validation implementation.
use graphite_schema::{
    decode_item, decode_record, Definition, RecordRef, RecordValidator, ReferenceResolver,
    Registry, Value,
};

struct Inventory(RecordRef);

impl ReferenceResolver for Inventory {
    fn has_record(&self, reference: &RecordRef) -> bool {
        reference == &self.0
    }

    fn has_node(&self, _: &str, _: u32) -> bool {
        false
    }
}

#[test]
fn shared_kotlin_producer_items_have_the_expected_values_and_failure() {
    let mut items = include_str!("fixtures/kotlin_fact_producer.jsonl").lines();
    let def: Definition = decode_item(items.next().unwrap().as_bytes()).unwrap();
    let registry = Registry::new([def]).unwrap();
    let record = decode_record(items.next().unwrap().as_bytes()).unwrap();
    let resolver = Inventory(record.reference.clone());
    registry.validate_record(&record, &resolver).unwrap();
    assert_eq!(record.roles["n"], Value::I64(i64::MIN));
    assert_eq!(record.roles["u"], Value::U64(u64::MAX));
    assert_eq!(record.roles["zero"], Value::F32(0x80000000));
    assert_eq!(record.roles["nan"], Value::F64(0x7ff8000000000001));
    assert_eq!(record.roles["maybe"], Value::Null);
    assert_eq!(record.roles["next"], Value::RecordRef(resolver.0.clone()));
    let invalid = decode_record(items.next().unwrap().as_bytes()).unwrap();
    assert!(!invalid.roles.contains_key("u"));
    assert!(registry.validate_record(&invalid, &resolver).is_err());
    assert!(items.next().is_none());
}
