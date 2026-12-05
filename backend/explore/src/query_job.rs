//! Accepted queries own capacity and metrics through execution and response construction.
use crate::guard::{CancelOnDrop, Outcome, QueryPermit};
use graphite_cypher::{CypherError, CypherResult};
use std::panic::{catch_unwind, AssertUnwindSafe};

pub(crate) enum JobError<E> {
    Query(E),
    Failed,
}

pub(crate) type QueryJobError = JobError<CypherError>;

pub(crate) async fn run<T: Send + 'static>(
    permit: QueryPermit,
    work: impl FnOnce(&QueryPermit) -> CypherResult<T> + Send + 'static,
) -> Result<T, QueryJobError> {
    run_classified(permit, work, |error| Outcome::of(Some(error))).await
}

pub(crate) async fn run_classified<T: Send + 'static, E: Send + 'static>(
    permit: QueryPermit,
    work: impl FnOnce(&QueryPermit) -> Result<T, E> + Send + 'static,
    classify: impl Fn(&E) -> Outcome + Send + 'static,
) -> Result<T, JobError<E>> {
    let _cancel = CancelOnDrop(permit.cancel.clone());
    tokio::task::spawn_blocking(move || {
        let mut permit = permit;
        let result = catch_unwind(AssertUnwindSafe(|| work(&permit)));
        let (outcome, result) = match result {
            Ok(Ok(value)) => (Outcome::Success, Ok(value)),
            Ok(Err(error)) => (classify(&error), Err(JobError::Query(error))),
            Err(_) => (Outcome::Failed, Err(JobError::Failed)),
        };
        permit.complete(outcome);
        result
    })
    .await
    .map_err(|_| JobError::Failed)?
}
