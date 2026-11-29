use super::*;
use crate::{
    io::Cursor,
    node::{is_constant_tag, TAG_LOCAL_VARIABLE},
};
use sha2::{Digest, Sha256};
const HEADER: i32 = 0x47524401;
const PAYLOAD_START: usize = 40;
const MAX_PAYLOAD: usize = 512 * 1024 * 1024;

pub(super) fn definitions() -> [Definition; 4] {
    let write = |name, meaning, group| {
        definition(
            name,
            meaning,
            [
                ("group", reference_type(NS, group)),
                ("position", ValueType::U32),
                ("statement_ordinal", ValueType::I32),
                ("local", ValueType::NodeRef),
                (
                    "constant",
                    ValueType::Nullable {
                        inner: Box::new(ValueType::NodeRef),
                    },
                ),
            ],
        )
    };
    [
        definition(
           "BranchSide",
           "One side of a stored branch scope, including a side with zero recorded definitions.",
           [
               ("branch_scope",reference_type("graphite.legacy.metadata","BranchScope")),
               ("true_side",ValueType::Bool),
           ],
        ),
     write(
           "BranchSideWrite",
           "One ordered write attributed to this side; the constant is null for a nonconstant write.",
           "BranchSide"),
     definition(
           "LocalWriteGroup",
           "The independent stored table of writes to one tracked local.",
           [
               ("local",ValueType::NodeRef),
           ],
        ),
     write(
           "LocalWrite",
           "One write in a tracked local's complete stored write table, including writes outside either branch side.",
           "LocalWriteGroup"),
    ]
}
fn count(c: &mut Cursor<'_>, min: usize) -> Result<usize, FactError> {
    let n = usize::try_from(c.i32()?).map_err(|_| invalid("negative branch-definition count"))?;
    if n > c.remaining() / min {
        return Err(invalid("branch-definition count exceeds remaining bytes"));
    }
    Ok(n)
}
type Triple = [u8; 12];
fn entries<'a>(c: &mut Cursor<'a>) -> Result<&'a [Triple], FactError> {
    let n = count(c, 12)?;
    Ok(c.bytes(n * 12)?.as_chunks::<12>().0)
}
fn ordinal(t: &Triple) -> i32 {
    i32::from_be_bytes(t[..4].try_into().unwrap())
}
fn local(t: &Triple) -> u32 {
    u32::from_be_bytes(t[4..8].try_into().unwrap())
}
fn constant(t: &Triple) -> i32 {
    i32::from_be_bytes(t[8..].try_into().unwrap())
}

pub(super) struct Branches {
    bytes: Bytes,
}
impl Branches {
    pub fn open(
        bytes: Bytes,
        binding: &str,
        scope_count: u64,
        nodes: &LegacyDomain,
        control: &dyn FactControl,
    ) -> Result<Self, FactError> {
        let mut c = Cursor::new(&bytes);
        if c.i32()? != HEADER {
            return Err(invalid("unsupported graph.branchdefs header"));
        }
        let len =
            usize::try_from(c.i32()?).map_err(|_| invalid("negative branch-definition size"))?;
        let expected = c.bytes(32)?;
        if c.remaining() != len || len > MAX_PAYLOAD || super::super::hex(expected) != binding {
            return Err(invalid(
                "branch-definition size or metadata binding mismatch",
            ));
        }
        let payload = c.bytes(len)?;
        let mut hash = Sha256::new();
        for chunk in payload.chunks(65536) {
            control.checkpoint(1, chunk.len() as u64)?;
            hash.update(chunk);
        }
        if hash.finalize().as_slice() != expected {
            return Err(invalid("branch-definition payload digest mismatch"));
        }
        let mut c = Cursor::new(payload);
        let scopes = count(&mut c, 8)?;
        if scopes as u64 != scope_count {
            return Err(invalid(
                "branch-definition scope count differs from metadata",
            ));
        }
        // The lookup stores ranges into the verified payload. Side triples need no copy.
        let mut side_cursor = c.clone();
        for _ in 0..scopes {
            control.checkpoint(1, 0)?;
            entries(&mut c)?;
            entries(&mut c)?;
        }
        let groups = count(&mut c, 8)?;
        if groups > nodes.capacity() {
            return Err(invalid("too many branch-definition locals"));
        }
        let mut locals = BTreeMap::new();
        for _ in 0..groups {
            let id = c.u32()?;
            if nodes
                .checked_frame(id, control)?
                .is_none_or(|f| f[4] != TAG_LOCAL_VARIABLE)
            {
                return Err(invalid("branch-definition owner is not a local variable"));
            }
            let writes = entries(&mut c)?;
            let mut last = -1;
            for t in writes {
                control.checkpoint(1, 12)?;
                if ordinal(t) <= last || local(t) != id {
                    return Err(invalid("invalid order or owner in local write table"));
                }
                last = ordinal(t);
                let constant = constant(t);
                if constant != -1
                    && (constant < 0
                        || nodes
                            .checked_frame(constant as u32, control)?
                            .is_none_or(|f| !is_constant_tag(f[4])))
                {
                    return Err(invalid("branch-definition value is not a constant node"));
                }
            }
            if locals.insert(id, (writes, false)).is_some() {
                return Err(invalid("duplicate local write table"));
            }
        }
        if c.remaining() != 0 {
            return Err(invalid("trailing graph.branchdefs bytes"));
        }
        for _ in 0..scopes {
            let yes = entries(&mut side_cursor)?;
            let no = entries(&mut side_cursor)?;
            for (i, side) in [yes, no].into_iter().enumerate() {
                let mut last = -1;
                for t in side {
                    control.checkpoint(1, 12)?;
                    let ord = ordinal(t);
                    if ord <= last || (i == 1 && yes.binary_search_by_key(&ord, ordinal).is_ok()) {
                        return Err(invalid("invalid or repeated branch-side statement ordinal"));
                    }
                    last = ord;
                    let (table, used) = locals
                        .get_mut(&local(t))
                        .ok_or_else(|| invalid("branch side has no matching local table"))?;
                    if !table
                        .binary_search_by_key(&ord, ordinal)
                        .is_ok_and(|pos| table[pos] == *t)
                    {
                        return Err(invalid("branch side write differs from local table"));
                    }
                    *used = true;
                }
            }
        }
        for (_, used) in locals.values() {
            control.checkpoint(1, 0)?;
            if !used {
                return Err(invalid("local write table has no branch-side definition"));
            }
        }
        Ok(Self { bytes })
    }
    pub(super) fn scan(&self, out: &mut Output<'_>) -> Result<(), FactError> {
        let mut c = Cursor::at(&self.bytes, PAYLOAD_START);
        let scope = out.scope;
        for i in 0..count(&mut c, 8)? {
            for yes in [true, false] {
                let group = format!("{i}/{yes}");
                out.row("BranchSide", &group, || {
                    [
                        (
                            "branch_scope",
                            Value::RecordRef(fact_ref(
                                scope,
                                "graphite.legacy.metadata",
                                "BranchScope",
                                i,
                            )),
                        ),
                        ("true_side", Value::Bool(yes)),
                    ]
                })?;
                write_rows(
                    out,
                    "BranchSideWrite",
                    "BranchSide",
                    &group,
                    entries(&mut c)?,
                )?;
            }
        }
        for _ in 0..count(&mut c, 8)? {
            let id = c.u32()?;
            out.row("LocalWriteGroup", id, || [("local", node(scope, id))])?;
            write_rows(
                out,
                "LocalWrite",
                "LocalWriteGroup",
                &id.to_string(),
                entries(&mut c)?,
            )?;
        }
        Ok(())
    }
}
fn write_rows(
    out: &mut Output<'_>,
    name: &str,
    parent: &str,
    group: &str,
    writes: &[Triple],
) -> Result<(), FactError> {
    let scope = out.scope;
    for (i, t) in writes.iter().enumerate() {
        out.row(name, format!("{group}/{i}"), || {
            [
                (
                    "group",
                    Value::RecordRef(fact_ref(scope, NS, parent, group)),
                ),
                ("position", Value::U32(i as u32)),
                ("statement_ordinal", Value::I32(ordinal(t))),
                ("local", node(scope, local(t))),
                (
                    "constant",
                    if constant(t) == -1 {
                        Value::Null
                    } else {
                        node(scope, constant(t) as u32)
                    },
                ),
            ]
        })?;
    }
    Ok(())
}
