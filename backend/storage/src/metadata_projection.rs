//! Independent metadata inventories decoded from the shared physical/semantic catalogue.
//! This opt-in path never treats a truncated or unfamiliar section as an empty inventory.
use crate::facts::FactError;
use crate::io::{check_header, Cursor, Truncated, MAGIC_METADATA};
use crate::metadata::ComparisonOp;
use crate::node::{projection, projection::ProjectionContext, AnyValue, MethodDesc};
use graphite_schema::{Definition, FactRecord, OpaqueValue, RecordRef, Registry, Value};
use std::collections::BTreeMap;
use std::sync::OnceLock;

mod generated;

impl From<Truncated> for FactError {
    fn from(error: Truncated) -> Self {
        Self::Integrity(error.to_string())
    }
}

pub fn definitions() -> &'static [Definition] {
    static DEFINITIONS: OnceLock<Vec<Definition>> = OnceLock::new();
    DEFINITIONS.get_or_init(|| {
        serde_json::from_str(include_str!("metadata_projection/definitions.json"))
            .expect("generated metadata definitions must match the schema")
    })
}

/// Visits physical inventory occurrences, including declarations and empty groups with no nodes.
/// The callback may have received provisional rows when a later section fails; only a successful
/// return establishes complete consumption of the stored metadata, not complete extraction.
pub fn scan(
    data: &[u8],
    cx: &impl ProjectionContext,
    selected: Option<&graphite_schema::DefinitionId>,
    visit: &mut dyn FnMut(&FactRecord) -> Result<(), FactError>,
) -> Result<Vec<u64>, FactError> {
    let progress = cx;
    let bounded = projection::BoundedProjection::new(cx);
    let cx = &bounded;
    let mut cursor = Cursor::new(data);
    let version = check_header(cursor.i32()?, MAGIC_METADATA)
        .ok_or_else(|| FactError::Integrity("invalid metadata header".into()))?;
    if !(crate::io::MIN_READABLE_VERSION..=crate::io::CURRENT_FORMAT_VERSION).contains(&version) {
        return Err(FactError::Unsupported(format!(
            "metadata version {version}"
        )));
    }
    let defs = definitions();
    if selected.is_some_and(|id| !defs.iter().any(|def| &def.id == id)) {
        return Err(FactError::Invalid("unknown metadata definition".into()));
    }
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    let registry = REGISTRY.get_or_init(|| {
        Registry::new(definitions().iter().cloned())
            .expect("invalid generated metadata definitions")
    });
    let mut occurrences = vec![0_u64; defs.len()];
    let mut emit = |index: usize, roles: BTreeMap<String, Value>| {
        progress.reserve(1, 0)?;
        let occurrence = occurrences[index];
        occurrences[index] += 1;
        let row = FactRecord {
            reference: RecordRef {
                scope: cx.scope().into(),
                definition: defs[index].id.clone(),
                id: occurrence.to_string(),
            },
            roles,
        };
        registry.validate_structure(&row)?;
        graphite_schema::encode_record(&row)?;
        if selected.is_none_or(|id| *id == row.reference.definition) {
            visit(&row)?;
        }
        bounded.reset();
        Ok(())
    };
    let mut counts = generated::fixed(&mut cursor, cx, version, &mut emit)?;
    let mut last = None;
    while cursor.remaining() != 0 {
        let header = cursor.i32()?;
        let (index, count) = generated::trailer(header, &mut cursor, cx, &mut emit)?;
        if last.is_some_and(|previous| index <= previous) {
            return Err(FactError::Integrity(
                "repeated or out-of-order metadata trailer".into(),
            ));
        }
        counts[index] = count;
        last = Some(index);
    }
    Ok(counts)
}

fn read_count(c: &mut Cursor<'_>, minimum: usize) -> Result<usize, FactError> {
    let at = c.position();
    let count = usize::try_from(c.i32()?)
        .map_err(|_| FactError::Integrity(format!("negative metadata count at {at}")))?;
    if count > c.remaining() / minimum {
        return Err(FactError::Integrity(format!(
            "metadata count exceeds remaining bytes at {at}"
        )));
    }
    Ok(count)
}
fn read_list(
    c: &mut Cursor<'_>,
    cx: &impl ProjectionContext,
    minimum: usize,
    mut read: impl FnMut(&mut Cursor<'_>) -> Result<Value, FactError>,
) -> Result<Value, FactError> {
    let count = read_count(c, minimum)?;
    if count > 65_536 {
        return Err(FactError::Invalid(
            "metadata collection exceeds portable element limit".into(),
        ));
    }
    cx.reserve(count, 0)?;
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        values.push(read(c)?);
    }
    Ok(Value::List(values))
}
fn read_text(c: &mut Cursor<'_>, cx: &impl ProjectionContext) -> Result<Value, FactError> {
    projection::text(cx, c.u32()?)
}
fn read_node(c: &mut Cursor<'_>, cx: &impl ProjectionContext) -> Result<Value, FactError> {
    let id = c.u32()?;
    projection::checked_node(cx, id)
}
fn read_method(c: &mut Cursor<'_>, cx: &impl ProjectionContext) -> Result<Value, FactError> {
    projection::method_value(cx, &MethodDesc::read_for_projection(c)?)
}
fn read_operator(c: &mut Cursor<'_>) -> Result<Value, FactError> {
    let ordinal = c.i32()?;
    let op = ComparisonOp::checked_from_ordinal(ordinal)
        .ok_or_else(|| FactError::Integrity(format!("invalid comparison operator {ordinal}")))?;
    Ok(Value::String(op.name().into()))
}
fn read_literal(
    c: &mut Cursor<'_>,
    cx: &impl ProjectionContext,
    version: u8,
    annotation: bool,
) -> Result<Value, FactError> {
    let value = AnyValue::read_for_projection(c, version, annotation)?;
    if annotation
        && version == 1
        && matches!(&value, AnyValue::Str(id) if cx.string(*id)?.is_empty())
    {
        projection::literal(cx, &AnyValue::Null)
    } else {
        projection::literal(cx, &value)
    }
}
fn read_opaque(c: &mut Cursor<'_>, length: usize, grammar: &str) -> Result<Value, FactError> {
    Ok(Value::Opaque(OpaqueValue {
        grammar: grammar.into(),
        text: c
            .bytes(length)?
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphite_schema::NodeRef;
    struct Context;
    impl ProjectionContext for Context {
        fn scope(&self) -> &str {
            "snapshot"
        }
        fn base_binding(&self) -> &str {
            "base"
        }
        fn node_version(&self) -> u8 {
            3
        }
        fn string(&self, id: u32) -> Result<&str, FactError> {
            [
                "A",
                "unused",
                "void",
                "A#Choice",
                "app",
                "sdk",
                "A#member",
                "Annotation",
                "value",
                "",
                "text",
            ]
            .get(id as usize)
            .copied()
            .ok_or_else(|| FactError::Integrity("missing dictionary entry".into()))
        }
        fn require_node(&self, id: u32) -> Result<(), FactError> {
            if id < 2 {
                Ok(())
            } else {
                Err(FactError::Integrity("missing node".into()))
            }
        }
        fn call_site_metadata(&self, _: u32) -> Result<(Option<i32>, Option<u32>), FactError> {
            Ok((None, None))
        }
    }
    fn ints(data: &mut Vec<u8>, values: &[i32]) {
        for value in values {
            data.extend_from_slice(&value.to_be_bytes());
        }
    }
    fn fixture() -> (Vec<u8>, Vec<usize>) {
        let mut data = Vec::new();
        ints(
            &mut data,
            &[
                MAGIC_METADATA | 3,
                1,
                0,
                1,
                0,
                2, // independent unused method
                1,
                0,
                0, // explicitly empty supertype inventory
                0, // subtype groups
                1,
                3,
                0, // enum inventory without a constant occurrence
                1,
                0,
                4, // class origin
                1,
                4,
                2,
                5,
                1,
                5,
                2, // repeated artifact dependency retained in order
                1,
                6,
                1,
                7,
                2,
                8,
            ],
        ); // two attributes with equal keys
        data.push(6); // explicitly tagged null
        ints(&mut data, &[8]);
        data.push(2);
        ints(&mut data, &[10]); // typed string
        ints(&mut data, &[1, 0, 0, 1, 0, 2, 0, 1, 2, 0, 0, 0]); // branch, repeated true node refs
        let mut complete = vec![data.len()];
        ints(&mut data, &[crate::metadata::MAGIC_METADATA_TRAILER | 1]);
        data.extend_from_slice(&[1; 32]);
        complete.push(data.len());
        ints(
            &mut data,
            &[crate::metadata::MAGIC_SYNTHETIC_IDENTITIES | 1, 1, 6],
        );
        data.extend_from_slice(&[3; 16]);
        complete.push(data.len());
        ints(
            &mut data,
            &[crate::metadata::MAGIC_CALL_SITE_ORDINALS_BINDING | 2],
        );
        data.extend_from_slice(&[2; 32]);
        complete.push(data.len());
        (data, complete)
    }
    #[test]
    fn independent_declarations_empty_groups_and_ordered_duplicates_survive() {
        let (data, _) = fixture();
        let mut rows = Vec::new();
        let counts = scan(&data, &Context, None, &mut |row| {
            rows.push(row.clone());
            Ok(())
        })
        .unwrap();
        assert_eq!(counts, [1, 1, 0, 1, 1, 1, 1, 1, 1, 1, 1]);
        let row = |name| {
            rows.iter()
                .find(|row| row.reference.definition.name == name)
                .unwrap()
        };
        assert_eq!(
            row("MethodDeclaration").roles["method"],
            Value::Record(BTreeMap::from([
                ("declaring_class".into(), Value::String("A".into())),
                ("name".into(), Value::String("unused".into())),
                ("parameter_types".into(), Value::List(vec![])),
                ("return_type".into(), Value::String("void".into()))
            ]))
        );
        assert_eq!(
            row("EnumValueInventory").roles["values"],
            Value::List(vec![])
        );
        let Value::List(dependencies) = &row("ArtifactDependencyInventory").roles["dependencies"]
        else {
            panic!("expected ordered dependencies")
        };
        assert_eq!(
            dependencies,
            &vec![1, 2]
                .into_iter()
                .map(|weight| Value::Record(BTreeMap::from([
                    ("artifact".into(), Value::String("sdk".into())),
                    ("weight".into(), Value::I32(weight))
                ])))
                .collect::<Vec<_>>()
        );
        let expected = Value::NodeRef(NodeRef {
            scope: "base".into(),
            id: 0,
        });
        assert_eq!(
            row("BranchScope").roles["true_branch"],
            Value::List(vec![expected.clone(), expected])
        );
        assert_eq!(
            row("SyntheticIdentity").roles["fingerprint"],
            Value::Opaque(OpaqueValue {
                grammar: "graphite.synthetic-fingerprint.v1".into(),
                text: "03".repeat(16)
            })
        );
        assert_eq!(
            row("CallSiteOrdinalsBinding").roles["digest"],
            Value::Opaque(OpaqueValue {
                grammar: "sha256-hex".into(),
                text: "02".repeat(32)
            })
        );
        for row in rows {
            assert_eq!(
                graphite_schema::decode_record(&graphite_schema::encode_record(&row).unwrap())
                    .unwrap(),
                row
            );
        }
    }
    #[test]
    fn truncated_unknown_and_repeated_sections_never_succeed_as_empty() {
        let (data, complete) = fixture();
        for end in 0..data.len() {
            let result = scan(&data[..end], &Context, None, &mut |_| Ok(()));
            assert_eq!(result.is_ok(), complete.contains(&end), "prefix {end}");
        }
        for count in [-1, i32::MAX] {
            let mut bad = data.clone();
            bad[4..8].copy_from_slice(&count.to_be_bytes());
            assert!(scan(&bad, &Context, None, &mut |_| Ok(())).is_err());
        }
        for header in [0x12345601, crate::metadata::MAGIC_METADATA_TRAILER | 1] {
            let mut bad = data.clone();
            ints(&mut bad, &[header]);
            bad.extend_from_slice(&[0; 32]);
            assert!(scan(&bad, &Context, None, &mut |_| Ok(())).is_err());
        }
        let mut bad = data;
        bad[8..12].copy_from_slice(&999_i32.to_be_bytes());
        assert!(scan(&bad, &Context, None, &mut |_| Ok(())).is_err());
    }

    #[test]
    fn metadata_literal_tags_are_strict_and_v1_annotation_null_remains_null() {
        let (mut bad, _) = fixture();
        let tag = bad
            .windows(5)
            .position(|bytes| bytes == [0, 0, 0, 8, 6])
            .unwrap()
            + 4;
        bad[tag] = 255;
        assert!(scan(&bad, &Context, None, &mut |_| Ok(())).is_err());

        // v1 has no origin/dependency sections and annotation values are raw string IDs.
        // The context deliberately reports node version 3: metadata's own version governs.
        let mut old = Vec::new();
        ints(
            &mut old,
            &[MAGIC_METADATA | 1, 0, 0, 0, 0, 1, 6, 1, 7, 1, 8, 9, 0],
        );
        let mut rows = Vec::new();
        scan(&old, &Context, None, &mut |row| {
            rows.push(row.clone());
            Ok(())
        })
        .unwrap();
        let Value::List(annotations) = &rows[0].roles["annotations"] else {
            panic!("annotations")
        };
        let Value::Record(annotation) = &annotations[0] else {
            panic!("annotation")
        };
        let Value::List(attributes) = &annotation["attributes"] else {
            panic!("attributes")
        };
        let Value::Record(attribute) = &attributes[0] else {
            panic!("attribute")
        };
        assert_eq!(
            attribute["value"],
            Value::ListTree(vec![graphite_schema::TreeToken::Leaf {
                variant: "null".into(),
                value: Value::Null
            }])
        );
    }
}
