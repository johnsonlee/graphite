//! Graphite Explorer server library.

pub mod c4;
pub mod endpoints;
mod facts;
mod facts_follow;
#[cfg(test)]
mod facts_node_tests;
mod facts_sources;
#[cfg(test)]
mod facts_system_tests;
mod graph_updates;
pub mod guard;
pub mod helpers;
pub mod mcp;
pub mod metrics;
pub mod openapi;
mod query_job;
pub mod registry;
pub mod routes;
pub mod serve;
pub mod topology;
pub mod wiring;

#[cfg(test)]
mod query_job_tests;
