use super::*;
use crate::io::{Cursor, MAGIC_RESOURCES};
use sha2::{Digest, Sha256};
fn blob<'a>(c: &mut Cursor<'a>) -> Result<&'a [u8], FactError> {
    let len =
        usize::try_from(c.i32()?).map_err(|_| invalid("negative graph.resources field size"))?;
    Ok(c.bytes(len)?)
}
fn text<'a>(c: &mut Cursor<'a>, control: &dyn FactControl) -> Result<&'a str, FactError> {
    let s = blob(c)?;
    if s.len() > graphite_schema::MAX_WIRE_BYTES {
        return Err(invalid(
            "resource path or source exceeds portable field limit",
        ));
    }
    control.checkpoint(1, s.len() as u64)?;
    std::str::from_utf8(s).map_err(|_| invalid("invalid UTF-8 in resource path or source"))
}
pub(super) fn scan(data: &[u8], out: &mut Output<'_>) -> Result<(), FactError> {
    let mut c = Cursor::new(data);
    if c.i32()? != MAGIC_RESOURCES | i32::from(crate::sidecar_wire::GRR_VERSION) {
        return Err(invalid("unsupported graph.resources header"));
    }
    let count = usize::try_from(c.i32()?).map_err(|_| invalid("negative resource count"))?;
    if count > c.remaining() / 12 {
        return Err(invalid("resource count exceeds physical entries"));
    }
    for id in 0..count {
        // BEGIN generated sidecar resource-read
        let path = text(&mut c, out.control)?;
        let source = text(&mut c, out.control)?;
        let content = blob(&mut c)?;
        // END generated sidecar resource-read
        let mut digest = Sha256::new();
        for (i, chunk) in content.chunks(65536).enumerate() {
            out.control.checkpoint(1, chunk.len() as u64)?;
            digest.update(chunk);
            let scope = out.scope;
            out.row("ResourceContentChunk", format!("{id}/{i}"), || {
                generated::ResourceContentChunk {
                    file: Value::RecordRef(fact_ref(scope, NS, "ResourceFile", id)),
                    ordinal: Value::U64(i as u64),
                    bytes: hex_value(chunk),
                }
                .fields()
            })?;
        }
        out.row("ResourceFile", id, || {
            generated::ResourceFile {
                path: Value::String(path.into()),
                source: Value::String(source.into()),
                byte_length: Value::U64(content.len() as u64),
                sha256: hex_value(&digest.finalize()),
            }
            .fields()
        })?;
    }
    if c.remaining() != 0 {
        return Err(invalid("trailing bytes in graph.resources"));
    }
    Ok(())
}
