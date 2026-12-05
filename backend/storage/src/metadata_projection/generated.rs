// Generated from schema/legacy-metadata.json by schema/generate_legacy_nodes.py.
use super::*;

#[rustfmt::skip]
pub(super) fn fixed(
    c: &mut Cursor<'_>,
    cx: &impl ProjectionContext,
    version: u8,
    emit: &mut impl FnMut(usize, BTreeMap<String, Value>) -> Result<(), FactError>,
) -> Result<Vec<u64>, FactError> {
    let mut counts = Vec::new();
    let count = if version >= 1 { read_count(c, 16)? } else { 0 };
    counts.push(count as u64);
    for _ in 0..count {
        let fields = BTreeMap::from([
            ("method".into(), read_method(c, cx)?),
        ]);
        emit(0, fields)?;
    }
    let count = if version >= 1 { read_count(c, 8)? } else { 0 };
    counts.push(count as u64);
    for _ in 0..count {
        let fields = BTreeMap::from([
            ("type".into(), read_text(c, cx)?),
            ("types".into(), read_list(c, cx, 4, |c| read_text(c, cx))?),
        ]);
        emit(1, fields)?;
    }
    let count = if version >= 1 { read_count(c, 8)? } else { 0 };
    counts.push(count as u64);
    for _ in 0..count {
        let fields = BTreeMap::from([
            ("type".into(), read_text(c, cx)?),
            ("types".into(), read_list(c, cx, 4, |c| read_text(c, cx))?),
        ]);
        emit(2, fields)?;
    }
    let count = if version >= 1 { read_count(c, 8)? } else { 0 };
    counts.push(count as u64);
    for _ in 0..count {
        let fields = BTreeMap::from([
            ("key".into(), read_text(c, cx)?),
            ("values".into(), read_list(c, cx, 1, |c| read_literal(c, cx, version, false))?),
        ]);
        emit(3, fields)?;
    }
    let count = if version >= 3 { read_count(c, 8)? } else { 0 };
    counts.push(count as u64);
    for _ in 0..count {
        let fields = BTreeMap::from([
            ("class_name".into(), read_text(c, cx)?),
            ("origin".into(), read_text(c, cx)?),
        ]);
        emit(4, fields)?;
    }
    let count = if version >= 3 { read_count(c, 8)? } else { 0 };
    counts.push(count as u64);
    for _ in 0..count {
        let fields = BTreeMap::from([
            ("artifact".into(), read_text(c, cx)?),
            ("dependencies".into(), read_list(c, cx, 8, |c| Ok(Value::Record(BTreeMap::from([("artifact".into(), read_text(c, cx)?), ("weight".into(), Value::I32(c.i32()?))]))))?),
        ]);
        emit(5, fields)?;
    }
    let count = if version >= 1 { read_count(c, 8)? } else { 0 };
    counts.push(count as u64);
    for _ in 0..count {
        let fields = BTreeMap::from([
            ("member_key".into(), read_text(c, cx)?),
            ("annotations".into(), read_list(c, cx, 8, |c| Ok(Value::Record(BTreeMap::from([("annotation_type".into(), read_text(c, cx)?), ("attributes".into(), read_list(c, cx, 5, |c| Ok(Value::Record(BTreeMap::from([("key".into(), read_text(c, cx)?), ("value".into(), read_literal(c, cx, version, true)?)]))))?)]))))?),
        ]);
        emit(6, fields)?;
    }
    let count = if version >= 1 { read_count(c, 36)? } else { 0 };
    counts.push(count as u64);
    for _ in 0..count {
        let fields = BTreeMap::from([
            ("condition".into(), read_node(c, cx)?),
            ("method".into(), read_method(c, cx)?),
            ("operator".into(), read_operator(c)?),
            ("comparand".into(), read_node(c, cx)?),
            ("true_branch".into(), read_list(c, cx, 4, |c| read_node(c, cx))?),
            ("false_branch".into(), read_list(c, cx, 4, |c| read_node(c, cx))?),
        ]);
        emit(7, fields)?;
    }
    counts.push(0);
    counts.push(0);
    counts.push(0);
    Ok(counts)
}

#[rustfmt::skip]
pub(super) fn trailer(
    header: i32,
    c: &mut Cursor<'_>,
    cx: &impl ProjectionContext,
    emit: &mut impl FnMut(usize, BTreeMap<String, Value>) -> Result<(), FactError>,
) -> Result<(usize, u64), FactError> {
    match header {
        1196578817 => {
            let count = 1;
            for _ in 0..count {
                let fields = BTreeMap::from([
                    ("digest".into(), read_opaque(c, 32, "sha256-hex")?),
                ]);
                emit(8, fields)?;
            }
            Ok((8, count as u64))
        }
        1196577537 => {
            let count = read_count(c, 20)?;
            for _ in 0..count {
                let fields = BTreeMap::from([
                    ("member".into(), read_text(c, cx)?),
                    ("fingerprint".into(), read_opaque(c, 16, "graphite.synthetic-fingerprint.v1")?),
                ]);
                emit(9, fields)?;
            }
            Ok((9, count as u64))
        }
        1196573186 => {
            let count = 1;
            for _ in 0..count {
                let fields = BTreeMap::from([
                    ("digest".into(), read_opaque(c, 32, "sha256-hex")?),
                ]);
                emit(10, fields)?;
            }
            Ok((10, count as u64))
        }
        _ => Err(FactError::Unsupported(format!("metadata trailer {header:#010x}"))),
    }
}
