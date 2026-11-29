//! GCP1 describes one JVM build's method-body processing under its recorded scope.
//! This rule deliberately has no meaning for dynamic dispatch or system-wide coverage.
use super::*;
use graphite_schema::{Coverage, RecordRef, Value};
use serde::Serialize;
use std::collections::BTreeMap;

const SIDECAR: &str = "graphite.legacy.sidecar";
const METADATA: &str = "graphite.legacy.metadata";

/// Public values describe this version's accepted family, anchor and conditions exactly.
#[derive(Serialize)]
pub struct MethodBodyRule {
    id: &'static str,
    meaning: &'static str,
    definitions: [DefinitionId; 2],
    domain_definition: DefinitionId,
    conditions: BTreeMap<String, String>,
}

pub fn method_body_rule() -> MethodBodyRule {
    MethodBodyRule {
        id: "graphite.jvm.gcp.method_body/1",
        meaning: "Local method-body processing under this build's recorded scope and transformations. Call sites describe calls emitted from the processed body. This does not close derived dispatch targets, source syntax, runtime or system-wide callers.",
        definitions: [definition("graphite.legacy.node", "CallSiteNode"), definition(METADATA, "BranchScope")],
        domain_definition: definition(METADATA, "MethodDeclaration"),
        conditions: BTreeMap::from([("analysis".into(), "recorded_method_body".into())]),
    }
}

/// A complete, base-bound inventory used by the rule, including a verified empty one.
#[derive(Serialize)]
pub struct BodyInventory {
    scope: String,
    definition: DefinitionId,
    count: u64,
}

#[derive(Serialize)]
pub struct BodyCoverage {
    state: Coverage,
    rule: &'static str,
    interpretation: &'static str,
    definition: DefinitionId,
    domain: RecordRef,
    conditions: BTreeMap<String, String>,
    method_identity: String,
    status: Option<String>,
    premises: Vec<RecordRef>,
    inventories: Vec<BodyInventory>,
}

impl BodyCoverage {
    pub fn evidence_available(&self) -> bool {
        !self.inventories.is_empty()
    }
}

fn definition(namespace: &str, name: &str) -> DefinitionId {
    super::super::sidecars::definition_id(namespace, name)
}

fn string(value: &Value) -> Result<&str, FactError> {
    if let Value::String(s) = value {
        Ok(s)
    } else {
        Err(FactError::Integrity("expected projected text".into()))
    }
}

fn identity(record: &FactRecord) -> Result<String, FactError> {
    let Value::Record(method) = &record.roles["method"] else {
        return Err(FactError::Integrity("invalid projected method".into()));
    };
    let mut name = format!(
        "{}.{}(",
        string(&method["declaring_class"])?,
        string(&method["name"])?
    );
    let Value::List(parameters) = &method["parameter_types"] else {
        return Err(FactError::Integrity("invalid method parameter list".into()));
    };
    for parameter in parameters {
        crate::node::push_type_descriptor(string(parameter)?, &mut name);
    }
    name.push(')');
    crate::node::push_type_descriptor(string(&method["return_type"])?, &mut name);
    Ok(name)
}

fn java_text(value: &Value) -> Option<&str> {
    let Value::Record(fields) = value else {
        return None;
    };
    match &fields["text"] {
        Value::String(text) => Some(text),
        _ => None, // An unpaired UTF-16 surrogate cannot match a UTF-8 method identity.
    }
}

impl LegacyFactStore {
    pub fn method_body_coverage(
        &self,
        target: &DefinitionId,
        method: &RecordRef,
        conditions: &BTreeMap<String, String>,
        control: &dyn FactControl,
    ) -> Result<BodyCoverage, FactError> {
        let rule = method_body_rule();
        let branch = target == &rule.definitions[1];
        if !rule.definitions.contains(target) {
            return Err(FactError::Unsupported(
                "GCP1 covers only local recorded calls and branch scopes".into(),
            ));
        }
        if conditions != &rule.conditions {
            return Err(FactError::Unsupported(
                "GCP1 requires analysis=recorded_method_body".into(),
            ));
        }
        if method.scope != self.spec.scope || method.definition != rule.domain_definition {
            return Err(FactError::Invalid(
                "GCP1 requires a method declaration in the selected base".into(),
            ));
        }
        let mut name = None;
        self.scan_controlled(&method.definition, control, &mut |record| {
            if record.reference == *method {
                name = Some(identity(record)?);
            }
            Ok(())
        })?;
        let name =
            name.ok_or_else(|| FactError::Invalid("method declaration does not exist".into()))?;
        let mut result = BodyCoverage {
            state: Coverage::Unknown,
            rule: rule.id,
            interpretation: rule.meaning,
            definition: target.clone(),
            domain: method.clone(),
            conditions: conditions.clone(),
            method_identity: name,
            status: None,
            premises: vec![
                method.clone(),
                RecordRef {
                    scope: method.scope.clone(),
                    definition: definition(SIDECAR, "StoredComponent"),
                    id: "graph.completeness".into(),
                },
            ],
            inventories: Vec::new(),
        };
        let count = |id: &DefinitionId| {
            self.spec
                .families
                .iter()
                .find(|f| &f.definition.id == id)
                .map(|f| f.count)
                .expect("generated GCP1 family")
        };
        let scope = definition(SIDECAR, "AnalysisScope");
        if count(&scope) == 0 {
            return Ok(result);
        }
        result.premises.push(RecordRef {
            scope: method.scope.clone(),
            definition: scope,
            id: "0".into(),
        });
        let options = definition(SIDECAR, "AnalysisScopeOption");
        result.inventories.push(BodyInventory {
            scope: method.scope.clone(),
            count: count(&options),
            definition: options,
        });
        let exceptions = definition(SIDECAR, "MethodEvidence");
        let mut code = None;
        let exception_count = self.scan_controlled(&exceptions, control, &mut |row| {
            if java_text(&row.roles["identity"]) == Some(&result.method_identity) {
                let Value::RecordRef(reference) = &row.roles["status"] else {
                    return Err(FactError::Integrity("missing method status code".into()));
                };
                result.premises.push(row.reference.clone());
                code = Some(reference.clone());
            }
            Ok(())
        })?;
        result.inventories.push(BodyInventory {
            scope: method.scope.clone(),
            definition: exceptions,
            count: exception_count,
        });
        // The Java producer stores exceptions. Its statusOf(method, inGraph=true) defaults to
        // ANALYZED only after we have consumed the entire bound exception inventory successfully.
        let status = if let Some(code) = code {
            let mut name = None;
            self.scan_controlled(&code.definition, control, &mut |row| {
                if row.reference == code {
                    name = java_text(&row.roles["name"]).map(str::to_owned);
                }
                Ok(())
            })?;
            result.premises.push(code);
            name.ok_or_else(|| FactError::Unsupported("unreadable GCP1 status name".into()))?
        } else {
            "ANALYZED".into()
        };
        result.state = match status.as_str() {
            "ANALYZED" => Coverage::Complete,
            "ANALYZED_WITHOUT_CONTROL_FLOW" if !branch => Coverage::Complete,
            "ANALYZED_WITHOUT_CONTROL_FLOW" | "INCOMPLETE" | "RESOLUTION_FAILED" => {
                Coverage::Partial {
                    gaps: vec![status.clone()],
                }
            }
            "NATIVE" | "NO_BODY" | "ABSTRACT" => Coverage::Unknown,
            "EXTERNAL" | "EXCLUDED_BY_SCOPE" | "NOT_EXPANDED" | "UNKNOWN_MEMBER" => {
                return Err(FactError::Integrity(
                    "GCP1 method entry uses a class/lookup-only status".into(),
                ))
            }
            _ => {
                return Err(FactError::Unsupported(format!(
                    "unknown GCP1 method status {status:?}"
                )))
            }
        };
        self.scan_controlled(target, control, &mut |_| Ok(()))?;
        result.status = Some(status);
        Ok(result)
    }
}
