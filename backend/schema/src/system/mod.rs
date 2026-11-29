//! Conditional operation binding for explicit system views. These are decoded
//! observations, not protocol extractors or a replacement for ordinary topology.
pub mod derivation;
pub mod profile;
mod resolve;
use crate::{Coverage, RecordRef, ReferenceResolver, SchemaError};
pub use resolve::exact_route_resolver;
use serde::{Deserialize, Serialize};

/// A service occurrence in this view. Content equality never collapses occurrences.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    pub identity: RecordRef,
    pub revision: Option<String>,
    pub request_coverage: Coverage,
    pub provider_coverage: Coverage,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub evidence: RecordRef,
    pub service: RecordRef,
    pub protocol: String,
    pub operation: String,
    pub path: String,
    pub destination_alias: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub evidence: RecordRef,
    pub environment: String,
    pub caller: RecordRef,
    pub alias: String,
    pub destination: RecordRef,
    /// Highest priority wins. Equal priority preserves all destinations.
    pub priority: i32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteDomain {
    pub caller: RecordRef,
    pub alias: String,
    pub environment: String,
    pub coverage: Coverage,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provider {
    pub evidence: RecordRef,
    pub service: RecordRef,
    pub protocol: String,
    pub operation: String,
    pub path: String,
    pub handler: RecordRef,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemView {
    pub identity: RecordRef,
    pub environment: String,
    pub service_inventory: Coverage,
    pub services: Vec<Service>,
    pub requests: Vec<Request>,
    pub routes: Vec<Route>,
    pub route_domains: Vec<RouteDomain>,
    pub providers: Vec<Provider>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BindingStatus {
    Bound,
    Candidates,
    Excluded,
    Unresolved,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub service: RecordRef,
    pub handler: RecordRef,
    /// Multiple observations supporting one target are preserved as premises.
    pub routes: Vec<RecordRef>,
    pub providers: Vec<RecordRef>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resolution {
    pub view: RecordRef,
    pub environment: String,
    pub rule: String,
    pub request: RecordRef,
    pub caller: RecordRef,
    pub status: BindingStatus,
    pub candidates: Vec<Candidate>,
    /// Exhaustiveness within this rule's static environment, never runtime completeness.
    pub candidate_domain_closed: bool,
    pub gaps: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Impact {
    pub service: RecordRef,
    pub handler: RecordRef,
    pub confirmed_sites: Vec<RecordRef>,
    pub possible_sites: Vec<RecordRef>,
    pub unresolved_sites: Vec<RecordRef>,
    pub unexamined_services: Vec<RecordRef>,
    pub exact_site_count: Option<u64>,
}

pub trait ResolutionControl {
    fn checkpoint(&self) -> Result<(), SchemaError>;
}
impl<F: Fn() -> Result<(), SchemaError>> ResolutionControl for F {
    fn checkpoint(&self) -> Result<(), SchemaError> {
        self()
    }
}

pub trait SystemResolver {
    /// The caller decodes the supported profile and supplies the complete leased
    /// reference domains. Unknown or invented evidence is rejected before resolution.
    fn resolve(
        &self,
        view: &SystemView,
        references: &dyn ReferenceResolver,
        control: &dyn ResolutionControl,
    ) -> Result<Vec<Resolution>, SchemaError>;
    fn impact(
        &self,
        view: &SystemView,
        references: &dyn ReferenceResolver,
        service: &RecordRef,
        handler: &RecordRef,
        control: &dyn ResolutionControl,
    ) -> Result<Impact, SchemaError>;
}
