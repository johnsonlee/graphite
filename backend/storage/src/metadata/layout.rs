// Generated from schema/legacy-metadata.json by schema/generate_legacy_nodes.py.
use super::*;

#[rustfmt::skip]
pub(super) fn fixed(c: &mut Cursor<'_>, m: &mut Metadata) -> Result<(), Truncated> {
    let version = m.version;
    m.methods = read_items(c, 16, MethodDesc::read)?;
    m.supertypes = read_items(c, 8, |c| Ok((c.u32()?, read_items(c, 4, Cursor::u32)?)))?;
    m.subtypes = read_items(c, 8, |c| Ok((c.u32()?, read_items(c, 4, Cursor::u32)?)))?;
    m.enum_values = read_items(c, 8, |c| Ok((c.u32()?, read_items(c, 1, |c| AnyValue::read(c, version))?)))?;
    if version >= 3 {
        m.class_origins = read_items(c, 8, |c| Ok((c.u32()?, c.u32()?)))?;
    }
    if version >= 3 {
        m.artifact_dependencies = read_items(c, 8, |c| Ok((c.u32()?, read_items(c, 8, |c| Ok((c.u32()?, c.i32()?)))?)))?;
    }
    m.member_annotations = read_items(c, 8, |c| Ok((c.u32()?, read_items(c, 8, |c| Ok((c.u32()?, read_items(c, 5, |c| Ok((c.u32()?, AnyValue::read_annotation(c, version)?)))?)))?)))?;
    m.branch_scopes = read_items(c, 36, |c| {
        let condition = c.u32()?;
        let method = MethodDesc::read(c)?;
        let operator = ComparisonOp::from_ordinal(c.i32()?);
        let comparand = c.u32()?;
        let true_branch = read_items(c, 4, Cursor::u32)?;
        let false_branch = read_items(c, 4, Cursor::u32)?;
        Ok(BranchScope { condition_node: condition, method, comparison: BranchComparison { op: operator, comparand }, true_branch, false_branch })
    })?;
    Ok(())
}

#[rustfmt::skip]
pub(super) fn optional(c: &mut Cursor<'_>, m: &mut Metadata) {
    while let Ok(header) = c.i32() {
        let result = match header {
            0x47525801 => c.skip(32),
            0x47525301 => c.i32().and_then(|n| c.skip(usize::try_from(n).unwrap_or(usize::MAX).saturating_mul(20))),
            0x47524202 => c.bytes(32).map(|bytes| m.call_site_ordinal_digest = bytes.try_into().ok()),
            _ => break,
        };
        if result.is_err() { break; }
    }
}

#[rustfmt::skip]
impl Metadata {
    pub(crate) fn visit_class_origins_keys<E>(&self, mut visit: impl FnMut(usize, StrId) -> Result<(), E>) -> Result<(), E> {
        for (index, row) in self.class_origins.iter().enumerate() { visit(index, row.0)?; }
        Ok(())
    }
}

#[rustfmt::skip]
impl Metadata {
    pub(crate) fn visit_member_annotations_keys<E>(&self, mut visit: impl FnMut(usize, StrId) -> Result<(), E>) -> Result<(), E> {
        for (index, row) in self.member_annotations.iter().enumerate() { visit(index, row.0)?; }
        Ok(())
    }
}
