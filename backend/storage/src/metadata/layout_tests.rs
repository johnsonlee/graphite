//! Independent GRM bytes exercise the ordinary metadata reader's compatibility contract.
use super::*;

fn words(bytes: &mut Vec<u8>, values: &[i32]) {
    for value in values {
        bytes.extend(value.to_be_bytes());
    }
}

fn graph_metadata(version: u8) -> Vec<u8> {
    let mut b = Vec::new();
    words(&mut b, &[0x47524d00 + i32::from(version), -1]); // absent method inventory
    words(&mut b, &[2, 8, 2, 5, 5, 8, 0]); // duplicate key and repeated supertype
    words(&mut b, &[0, 0]); // subtypes, enums
    if version >= 3 {
        words(&mut b, &[2, 17, 21, 17, 22]); // last origin wins in the lookup
        words(&mut b, &[1, 23, 2, 11, -7, 11, 6]);
    }
    words(&mut b, &[1, 29, 1, 30, 1, 31]); // one member, annotation and attribute
    if version == 1 {
        words(&mut b, &[41]);
    } else {
        b.push(0); // TAG_INT
        words(&mut b, &[-3]);
    }
    words(&mut b, &[0]); // branch scopes
    b
}

#[test]
fn ordinary_metadata_keeps_version_order_duplicates_and_indexes() {
    for version in 1..=crate::io::CURRENT_FORMAT_VERSION {
        let bytes = graph_metadata(version);
        let metadata = Metadata::parse(&bytes).unwrap();
        assert_eq!(metadata.version, version);
        assert!(metadata.methods.is_empty());
        assert_eq!(metadata.supertypes, [(8, vec![5, 5]), (8, vec![])]);
        assert_eq!(metadata.supertypes_index[&8], 1);
        assert_eq!(metadata.member_annotation_index[&29], 0);
        let value = if version == 1 {
            AnyValue::Str(41)
        } else {
            AnyValue::Int(-3)
        };
        assert_eq!(
            metadata.member_annotations,
            [(29, vec![(30, vec![(31, value)])])]
        );
        if version >= 3 {
            assert_eq!(metadata.class_origins, [(17, 21), (17, 22)]);
            assert_eq!(metadata.class_origin_index[&17], 22);
            assert_eq!(
                metadata.artifact_dependencies,
                [(23, vec![(11, -7), (11, 6)])]
            );
        } else {
            assert!(metadata.class_origins.is_empty());
            assert!(metadata.artifact_dependencies.is_empty());
        }
        assert!(matches!(
            Metadata::parse(&bytes[..bytes.len() - 1]),
            Err(MetadataError::Truncated(_))
        ));
    }
}

#[test]
fn ordinary_trailers_stop_at_the_first_unknown_or_incomplete_section() {
    let mut bound = graph_metadata(3);
    words(&mut bound, &[0x47525801]);
    bound.extend([19; 32]);
    words(&mut bound, &[0x47525301, 2]);
    bound.extend([23; 40]);
    words(&mut bound, &[0x47524202]);
    bound.extend([37; 32]);
    for suffix in [
        vec![],
        vec![0x47],
        [0x47524202i32.to_be_bytes().as_slice(), &[0; 31]].concat(),
        [0x47525301i32.to_be_bytes(), (-1i32).to_be_bytes()].concat(),
        [
            0x47525802i32.to_be_bytes().as_slice(),
            &0x47524202i32.to_be_bytes(),
            &[67; 32],
        ]
        .concat(),
    ] {
        let mut bytes = bound.clone();
        bytes.extend(suffix);
        assert_eq!(
            Metadata::parse(&bytes).unwrap().call_site_ordinal_digest,
            Some([37; 32])
        );
    }
}
