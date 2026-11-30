//! Cancellation at the response publication boundary must cover delegated operations too.
use super::*;
use crate::{guard::CypherGuard, registry::LoadMode};
use graphite_storage::{facts::FactWriter, GraphSource};
use serde_json::Value;

struct Fixture(std::path::PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn completed_fact_responses_cannot_bypass_final_cancellation() {
    let fixture = Fixture(std::env::temp_dir().join(format!(
        "graphite-facts-completion-{}",
        uuid::Uuid::new_v4()
    )));
    std::fs::create_dir(&fixture.0).unwrap();
    let registry = crate::registry::GraphRegistry::new(fixture.0.clone(), LoadMode::Mapped);
    let projection: Value = serde_json::from_str(include_str!(
        "../../schema/tests/fixtures/projection_v1.json"
    ))
    .unwrap();
    let definition = json!({"namespace":"test","name":"occurrence","version":"1"});
    for name in ["S", "one", "two"] {
        let dir = fixture.0.join(name);
        graphite_storage::interchange::import_json(
            br#"{"version":1,"methods":[],"edges":[],"nodes":[]}"#.as_slice(),
            &dir,
        )
        .unwrap();
        let binding = FactStore::base_binding(&GraphSource::open(&dir).unwrap()).unwrap();
        if name == "S" {
            let spec = serde_json::from_value(json!({
                "scope":name,"base_binding":binding,"runs":[],"coverage":[],
                "families":[{"count":5,"definition":{"id":definition,"meaning":"an occurrence",
                    "identity":[],"dependencies":[],"roles":{"text":{"required":true,"value_type":{"kind":"string"}}}}}],
                "qualification":{"version":1,"counts":{"runs":2,"bases":4,"batches":1,"batch_members":1,"assignments":7,"domains":3,"claims":2}}
            })).unwrap();
            let rows = ["direct", "empty", "batched", "derived", "cycle"].map(|id| {
                Ok(serde_json::from_value(json!({
                    "reference":{"scope":name,"definition":definition,"id":id},
                    "roles":{"text":{"kind":"string","value":id}}
                }))
                .unwrap())
            });
            let items = include_str!("../../schema/tests/fixtures/qualification_v1.jsonl")
                .lines()
                .map(|line| Ok(serde_json::from_str(line).unwrap()));
            FactWriter::write_qualified_controlled(&dir, spec, rows, items, &[], &()).unwrap();
        } else {
            let spec = serde_json::from_value(json!({
                "scope":name,"base_binding":binding,"runs":[],"coverage":[],
                "families":[{"count":2,"definition":projection["source"]}],
                "projections":[projection["projection"]]
            }))
            .unwrap();
            let rows = projection["records"].as_array().unwrap().iter().map(|row| {
                let mut row = row.clone();
                row["reference"]["scope"] = json!(name);
                Ok(serde_json::from_value(row).unwrap())
            });
            FactWriter::write(&dir, spec, rows).unwrap();
        }
        registry.load(name, &dir, None).unwrap();
    }
    let cases = [
        (
            vec!["one", "two"],
            json!({"kind":"project","projection":projection["projection"]["id"],"limit":1}),
        ),
        (vec!["one", "two"], json!({"kind":"inventory"})),
        (vec!["one", "two"], json!({"kind":"projections"})),
        (
            vec!["one", "two"],
            json!({"kind":"select","selection":{"definition":projection["source"]["id"]}}),
        ),
        (
            vec!["S", "one"],
            json!({"kind":"evidence","record":{"scope":"S","definition":definition,"id":"direct"}}),
        ),
        (
            vec!["S", "one"],
            json!({"kind":"coverage","scope":"S","definition":definition,"domain":{"kind":"scope"},"conditions":{"env":"prod"}}),
        ),
        (
            vec!["S", "one"],
            json!({"kind":"qualification","scope":"S","item_kind":"run","id":"run-a"}),
        ),
    ];
    for (graphs, operation) in cases {
        let request: Request =
            serde_json::from_value(json!({"graphs":graphs,"operation":operation})).unwrap();
        let leases = registry.acquire_ids(&request.graphs).ok().unwrap();
        // Count phase-boundary polls, excluding variable indexing work.
        // The dry run must finish real dispatch and response serialization.
        // Populate graph-source validation caches before counting checkpoints.
        execute_inner(&request, &leases, &(), "test").unwrap();
        let ticks = Cell::new(0);
        let bytes = execute_inner(
            &request,
            &leases,
            &|work, bytes| {
                if work == 0 && bytes == 0 {
                    ticks.set(ticks.get() + 1);
                }
                Ok(())
            },
            "test",
        )
        .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["execution_complete"], true, "{operation}");
        let guard = CypherGuard::new(1, 60_000);
        let permit = guard.try_acquire(None).ok().unwrap();
        let control = Control::new(&permit);
        let remaining = Cell::new(ticks.get());
        let result = execute(
            &request,
            &leases,
            &|work, bytes| {
                if work == 0 && bytes == 0 {
                    if remaining.get() == 0 {
                        // All dispatch phases have finished. Cancel at the final
                        // publication boundary while response and leases are owned.
                        permit.cancel.cancel();
                    } else {
                        remaining.set(remaining.get() - 1);
                    }
                }
                control.checkpoint(work, bytes)
            },
            "test",
        );
        assert!(
            matches!(result, Err(Error::Facts(FactError::Interrupted))),
            "{operation}: cancelled response was published"
        );
        assert!(
            matches!(*control.error.borrow(), Some(CypherError::Cancelled)),
            "{operation}"
        );
    }
}
