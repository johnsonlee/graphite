//! Required string dependencies of virtual Method consumers.
use super::{
    node_integrity::{read_error, TraversalPoll},
    props, Executor,
};
use crate::value::MethodRef;
use crate::CypherResult;
use graphite_storage::node::{MethodStringField, NodeReadError};

#[derive(Clone, Copy)]
pub(super) enum MethodRead {
    None,
    Field(MethodStringField),
    Signature,
    All,
}

impl Executor {
    pub(super) fn method_property_read(&self, method: MethodRef, key: &str) -> MethodRead {
        use MethodStringField as Field;
        match key {
            "class" => MethodRead::Field(Field::DeclaringClass),
            "name" => MethodRead::Field(Field::Name),
            "parameter_types" => MethodRead::Field(Field::ParameterTypes),
            "return_type" => MethodRead::Field(Field::ReturnType),
            "signature" => MethodRead::Signature,
            key if props::GENERIC_METHOD_KEYS.contains(&key)
                && self.graph(method.source).declared_types().is_some() =>
            {
                MethodRead::All
            }
            _ => MethodRead::None,
        }
    }

    pub(super) fn validate_method_read(
        &self,
        method: MethodRef,
        read: MethodRead,
    ) -> CypherResult<()> {
        if matches!(read, MethodRead::None) {
            return Ok(());
        }
        let source = &self.sources[method.source as usize];
        let Some(descriptor) = source.graph.methods().get(method.index as usize) else {
            return Ok(());
        };
        // Scalars and short selected parameter lists do bounded integer checks.
        // Their enclosing scan/evaluator and final publication own deadline checks.
        // Whole Method reads keep their exact controls: they also guard recursive
        // result materialization, which has no outer scan cadence.
        let exact = matches!(read, MethodRead::All);
        let long_parameters = matches!(
            read,
            MethodRead::Signature | MethodRead::Field(MethodStringField::ParameterTypes)
        ) && descriptor.parameter_types.len() > 1024;
        let mut cadence = TraversalPoll::default();
        let result = source.graph.validate_method_record(
            descriptor,
            |field| match read {
                MethodRead::None => false,
                MethodRead::Field(required) => field == required,
                MethodRead::Signature => field != MethodStringField::ReturnType,
                MethodRead::All => true,
            },
            || {
                if exact || self.cancel.cancellation_signalled() {
                    self.cancel.integrity_checkpoint()
                } else if long_parameters {
                    cadence.fixed(&self.cancel)
                } else {
                    Ok(())
                }
            },
        );
        // A large walk ends with an exact check. For bounded reads, preserve the
        // deadline/control priority before reporting an invalid consumed ID.
        if !exact
            && !matches!(&result, Err(NodeReadError::Control(_)))
            && (long_parameters || result.is_err())
        {
            self.cancel.integrity_checkpoint()?;
        }
        result.map_err(|error| read_error(&source.id, error))
    }

    pub(super) fn method_readable(&self, method: MethodRef, read: MethodRead) -> bool {
        self.validate_method_read(method, read)
            .map_err(|error| self.note_access_failure(error))
            .is_ok()
    }
}
