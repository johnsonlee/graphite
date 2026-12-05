//! GTY01–05 use their original table row domains. Only GTY05 carries erased
//! signature rows; earlier versions retain the literal stored descriptor.
use super::super::pinned::Pinned;
use super::*;
use crate::{strings::StringTable, types::DeclaredTypes};
const TYPE: &str = "DeclaredType";
const RAW: &str = "ErasedMethodSignature";
const FIELD: &str = "DeclaredField";
const METHOD: &str = "DeclaredMethod";
const CLASS: &str = "DeclaredClass";
const MF: &str = "MethodTypeParameter";
const CF: &str = "ClassTypeParameter";
pub(in crate::facts) struct Types {
    table: DeclaredTypes,
}
fn link(scope: &str, family: &str, id: usize) -> Value {
    Value::RecordRef(fact_ref(scope, NS, family, id))
}
fn optional(scope: &str, family: &str, id: Option<usize>) -> Value {
    id.map_or(Value::Null, |id| link(scope, family, id))
}
fn refs(
    scope: &str,
    ids: impl ExactSizeIterator<Item = usize>,
    control: &dyn FactControl,
) -> Result<Value, FactError> {
    let n = ids.len();
    control.checkpoint(n as u64, 0)?;
    if n > graphite_schema::MAX_ELEMENTS || n > graphite_schema::MAX_WIRE_BYTES / scope.len().max(1)
    {
        return Err(invalid("declared-type list exceeds portable row limit"));
    }
    Ok(Value::List(ids.map(|i| link(scope, TYPE, i)).collect()))
}
impl Types {
    pub(in crate::facts) fn open(
        source: Option<&(Pinned, [u8; 32])>,
        binding: Option<[u8; 32]>,
        metadata: [u8; 32],
        strings: &StringTable,
        control: &dyn FactControl,
    ) -> Result<Option<Self>, FactError> {
        let Some(binding) = binding else {
            return Ok(None);
        };
        let (file, digest) = source.ok_or_else(|| invalid("bound graph.types is missing"))?;
        if binding != *digest {
            return Err(invalid(
                "graph.types disagrees with forward.properties digest",
            ));
        }
        let bytes = file.verified_copy(digest, control)?;
        Ok(Some(Self {
            table: DeclaredTypes::for_fact_projection(&bytes, metadata, strings, control)?,
        }))
    }
    fn scope(&self, snapshot: &str, family: &str, i: usize, j: usize, text: &str) -> Value {
        let raw = self.table.stored_scope(family, i, j);
        let target = |a, b| raw.and_then(|(tag, id)| (tag == a || tag == b).then_some(id));
        object(
            generated::GtyScope {
                text: Value::String(text.into()),
                tag: raw.map_or(Value::Null, |(tag, _)| Value::U32(tag.into())),
                class: optional(snapshot, CLASS, target(1, 3)),
                method: optional(snapshot, METHOD, target(2, 4)),
            }
            .fields(),
        )
    }
    pub(super) fn scan(&self, out: &mut Output<'_>) -> Result<(), FactError> {
        let s = out.scope;
        let ctrl = out.control;
        let table = &self.table;
        if out.selected.is_none_or(|n| n == TYPE) {
            for i in 0..table.type_count() {
                out.try_row(TYPE, i, || {
                    let t = table.type_expr(i);
                    Ok(generated::DeclaredType {
                        kind: Value::String(t.kind.into()),
                        name: Value::String(t.name.into()),
                        scope: self.scope(s, TYPE, i, 0, &t.scope),
                        owner: optional(s, TYPE, t.owner),
                        component: optional(s, TYPE, t.component),
                        variance: Value::String(t.variance.into()),
                        arguments: refs(s, t.arguments.iter().copied(), ctrl)?,
                    }
                    .fields())
                })?;
            }
        }
        if out.selected.is_none_or(|n| n == RAW) {
            for (i, (params, ret)) in table.erased_signatures().enumerate() {
                out.try_row(RAW, i, || {
                    Ok(generated::ErasedMethodSignature {
                        parameters: refs(s, params.iter().map(|&id| id as usize), ctrl)?,
                        returns: link(s, TYPE, ret),
                    }
                    .fields())
                })?;
            }
        }
        if out.selected.is_none_or(|n| n == FIELD) {
            for (i, ([owner, name, descriptor], ty)) in table.field_entries().enumerate() {
                out.row(FIELD, i, || {
                    generated::DeclaredField {
                        owner: Value::String(owner.into_owned()),
                        name: Value::String(name.into_owned()),
                        descriptor: Value::String(descriptor.into_owned()),
                        erased_type: optional(s, TYPE, table.erased_members(false, i)),
                        declared_type: link(s, TYPE, ty),
                    }
                    .fields()
                })?;
            }
        }
        if out.selected.is_none_or(|n| matches!(n, METHOD | MF)) {
            for (i, ([owner, name, descriptor], m)) in table.method_entries().enumerate() {
                out.try_row(METHOD, i, || {
                    Ok(generated::DeclaredMethod {
                        owner: Value::String(owner.into_owned()),
                        name: Value::String(name.into_owned()),
                        descriptor: Value::String(descriptor.into_owned()),
                        erased_signature: optional(s, RAW, table.erased_members(true, i)),
                        parameters: refs(s, m.parameters.iter(), ctrl)?,
                        returns: link(s, TYPE, m.returns),
                    }
                    .fields())
                })?;
                for (j, p) in m.type_parameters.iter().enumerate() {
                    out.try_row(MF, format!("{i}/{j}"), || {
                        Ok(generated::MethodTypeParameter {
                            declaration: link(s, METHOD, i),
                            position: Value::U32(j as u32),
                            name: Value::String(p.name.into()),
                            scope: self.scope(s, METHOD, i, j, &p.scope),
                            bounds: refs(s, p.bounds.iter().copied(), ctrl)?,
                        }
                        .fields())
                    })?;
                }
            }
        }
        if out.selected.is_none_or(|n| matches!(n, CLASS | CF)) {
            for (i, (name, c)) in table.class_entries().enumerate() {
                out.try_row(CLASS, i, || {
                    Ok(generated::DeclaredClass {
                        name: Value::String(name.into()),
                        superclass: optional(s, TYPE, c.superclass),
                        interfaces: refs(s, c.interfaces.iter().copied(), ctrl)?,
                    }
                    .fields())
                })?;
                for (j, p) in c.type_parameters.iter().enumerate() {
                    out.try_row(CF, format!("{i}/{j}"), || {
                        Ok(generated::ClassTypeParameter {
                            declaration: link(s, CLASS, i),
                            position: Value::U32(j as u32),
                            name: Value::String(p.name.into()),
                            scope: self.scope(s, CLASS, i, j, &p.scope),
                            bounds: refs(s, p.bounds.iter().copied(), ctrl)?,
                        }
                        .fields())
                    })?;
                }
            }
        }
        Ok(())
    }
}
