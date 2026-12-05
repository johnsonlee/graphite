//! Dependencies of one public property; whole-node readers retain checked_node.
use super::*;
use crate::engine::Executor;
use crate::value::NodeRef;
use crate::{CypherError, CypherResult};

pub(super) struct SelectedRead<'a> {
    pub(super) ex: &'a Executor,
    pub(super) node: NodeRef,
    steps: usize,
}

impl<'a> SelectedRead<'a> {
    pub(super) fn new(ex: &'a Executor, node: NodeRef) -> Self {
        Self { ex, node, steps: 0 }
    }

    pub(super) fn string(&mut self, id: u32) -> CypherResult<()> {
        if self.steps.is_multiple_of(1024) {
            self.ex.cancel.integrity_checkpoint()?;
        }
        self.steps += 1;
        if id as usize >= self.ex.graph(self.node.source).strings().len() {
            self.ex.cancel.integrity_checkpoint()?;
            return Err(CypherError::Integrity {
                graph: self.ex.sources[self.node.source as usize].id.to_string(),
                node: Some(self.node.id),
                reason: format!("invalid string ID {id}"),
            });
        }
        Ok(())
    }

    pub(super) fn method(&mut self, method: &MethodDesc, part: &str) -> CypherResult<()> {
        // Signature uses owner/name/parameters; descriptor uses parameters/return.
        if part != "descriptor" {
            self.string(method.declaring_class)?;
            self.string(method.name)?;
        }
        for &id in &method.parameter_types {
            self.string(id)?;
        }
        if part != "signature" {
            self.string(method.return_type)?;
        }
        Ok(())
    }

    pub(super) fn any(&mut self, value: &AnyValue) -> CypherResult<()> {
        if self.steps.is_multiple_of(1024) {
            self.ex.cancel.integrity_checkpoint()?;
        }
        self.steps += 1;
        match value {
            AnyValue::Str(id) => self.string(*id)?,
            AnyValue::EnumRef {
                enum_class,
                enum_name,
            } => {
                self.string(*enum_class)?;
                self.string(*enum_name)?;
            }
            AnyValue::List(values) => {
                for value in values {
                    self.any(value)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn annotations(
        &mut self,
        values: &[(StrId, AnyValue)],
        key: Option<&str>,
    ) -> CypherResult<()> {
        for (id, value) in values {
            self.string(*id)?;
            if key.is_none_or(|key| self.ex.graph(self.node.source).str(*id) == key) {
                self.any(value)?;
                if key.is_some() {
                    break;
                }
            }
        }
        Ok(())
    }

    pub(super) fn declaration(&mut self, node: &Node) -> CypherResult<()> {
        if !declaration_bearing(node) || self.ex.graph(self.node.source).declared_types().is_none()
        {
            return Ok(());
        }
        match &node.kind {
            NodeKind::Field {
                declaring_class,
                name,
                field_type,
                ..
            } => {
                self.string(*declaring_class)?;
                self.string(*name)?;
                self.string(*field_type)?;
            }
            NodeKind::Parameter { method, .. } => self.method(method, "all")?,
            NodeKind::Return { method, .. } => self.method(method, "all")?,
            _ => {}
        }
        Ok(())
    }
}
