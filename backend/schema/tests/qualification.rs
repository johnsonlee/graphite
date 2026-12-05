use graphite_schema::qualification::*;
use graphite_schema::*;
use std::collections::BTreeMap;

const FIXTURE: &str = include_str!("fixtures/qualification_v1.jsonl");
fn items() -> Vec<Item> {
    FIXTURE
        .lines()
        .map(|l| decode_item(l.as_bytes()).unwrap())
        .collect()
}
fn definition() -> DefinitionId {
    DefinitionId {
        namespace: "test".into(),
        name: "occurrence".into(),
        version: "1".into(),
    }
}
fn record(id: &str) -> RecordRef {
    RecordRef {
        scope: "S".into(),
        definition: definition(),
        id: id.into(),
    }
}
fn key(id: &str) -> Key {
    Key {
        scope: "S".into(),
        id: id.into(),
    }
}
fn registry() -> Registry {
    Registry::new([Definition {
        id: definition(),
        meaning: "an occurrence".into(),
        roles: BTreeMap::from([(
            "text".into(),
            Role {
                required: true,
                value_type: ValueType::String,
            },
        )]),
        identity: vec![],
        dependencies: Default::default(),
    }])
    .unwrap()
}
struct Source;
impl ReferenceResolver for Source {
    fn has_record(&self, r: &RecordRef) -> bool {
        r.scope == "S"
            && r.definition == definition()
            && matches!(
                r.id.as_str(),
                "direct" | "empty" | "batched" | "derived" | "cycle"
            )
    }
    fn has_node(&self, _: &str, _: u32) -> bool {
        false
    }
}
impl Resolver for Source {}
fn build<'a>(registry: &'a Registry, items: Vec<Item>) -> Result<Qualification<'a>, SchemaError> {
    Qualification::compile(
        Inputs {
            scope: "S",
            registry,
            runs: &[],
            coverage: &[],
            resolver: &Source,
        },
        items,
        &mut Work::new(&mut || Ok(())),
    )
}
fn evidence(q: &Qualification, id: &str) -> EffectiveEvidence {
    q.qualify_record(&record(id), &mut Work::new(&mut || Ok(())))
        .unwrap()
}
fn cover(q: &Qualification, domain: &str) -> EffectiveCoverage {
    q.effective_coverage(
        &definition(),
        domain,
        &BTreeMap::from([("env".into(), "prod".into())]),
        &mut Work::new(&mut || Ok(())),
    )
    .unwrap()
}
#[test]
fn defaults_override_explicit_empty_and_two_independent_runs() {
    let registry = registry();
    let q = build(&registry, items()).unwrap();
    let direct = evidence(&q, "direct");
    assert_eq!(direct.support, Support::Grounded);
    assert_eq!(direct.bases, [key("A"), key("B")].into());
    let batched = evidence(&q, "batched");
    assert_eq!(batched.layers.len(), 4);
    assert_eq!(batched.layers[2].mode, Mode::Replace);
    assert_eq!(batched.bases, direct.bases);
    let empty = evidence(&q, "empty");
    assert!(empty.bases.is_empty());
    assert_eq!(empty.support, Support::Unknown);
    assert_eq!(evidence(&q, "derived").support, Support::Unknown);
    assert_eq!(evidence(&q, "cycle").support, Support::Cyclic);
    let mut grounded = items();
    for i in &mut grounded {
        if let Item::Assignment {
            target: Target::Record { reference },
            bases,
            ..
        } = i
        {
            if reference.id == "empty" || reference.id == "cycle" {
                bases.push(key("A"));
            }
        }
    }
    let q = build(&registry, grounded).unwrap();
    assert_eq!(evidence(&q, "derived").support, Support::Grounded);
    assert_eq!(evidence(&q, "cycle").support, Support::Grounded);
}
#[test]
fn coverage_uses_only_claim_evidence_and_respects_explicit_disjointness() {
    let registry = registry();
    let q = build(&registry, items()).unwrap();
    let all = cover(&q, "all");
    assert!(!all.closed());
    assert_eq!(all.exceptions, [key("method-partial")]);
    assert_eq!(
        cover(&q, "left").state,
        Coverage::Partial {
            gaps: vec!["parser".into()]
        }
    );
    assert!(cover(&q, "right").closed());
    let mut overlap = items();
    for i in &mut overlap {
        if let Item::Domain { id, split, .. } = i {
            if id == "left" {
                *split = None;
            }
        }
    }
    let q = build(&registry, overlap).unwrap();
    let right = cover(&q, "right");
    assert!(!right.closed());
    assert_eq!(right.overlaps, [key("method-partial")]);
    let mut unsupported = items();
    for i in &mut unsupported {
        if let Item::Claim { id, bases, .. } = i {
            if id == "scope-complete" {
                bases.clear()
            }
        }
    }
    let q = build(&registry, unsupported).unwrap();
    assert_eq!(cover(&q, "right").state, Coverage::Unknown);
    assert_eq!(cover(&q, "missing").state, Coverage::Unknown);
}
#[test]
fn contradictory_claims_stay_open_and_unavailable_scope_preserves_unknown() {
    let registry = registry();
    let mut data = items();
    let mut extra = data.last().unwrap().clone();
    if let Item::Claim { id, coverage, .. } = &mut extra {
        *id = "conflict".into();
        *coverage = Coverage::Complete
    }
    data.push(extra);
    let q = build(&registry, data).unwrap();
    let left = cover(&q, "left");
    assert_eq!(left.conflicts.len(), 2);
    assert!(!left.closed());
    let q = build(&registry, vec![]).unwrap();
    assert_eq!(evidence(&q, "direct").support, Support::Unknown);
    assert!(!cover(&q, "all").closed());
}
#[test]
fn rejects_malformed_structure_references_and_untyped_locators() {
    let registry = registry();
    let original = items();
    let changes: [fn(&mut Vec<Item>); 6] = [
        |v| v.push(v[0].clone()),
        |v| {
            if let Item::Basis {
                source: Basis::Direct { run, .. },
                ..
            } = &mut v[2]
            {
                run.scope = "elsewhere".into()
            }
        },
        |v| {
            if let Item::Basis {
                source: Basis::Direct {
                    locator: Some(l), ..
                },
                ..
            } = &mut v[2]
            {
                l.subject = Subject::RunInput { index: 1 }
            }
        },
        |v| {
            if let Item::Basis {
                source: Basis::Direct {
                    locator: Some(l), ..
                },
                ..
            } = &mut v[2]
            {
                l.details.roles.insert("text".into(), Value::Bool(true));
            }
        },
        |v| {
            if let Item::Domain { parent, .. } = &mut v[15] {
                *parent = Some("left".into())
            }
        },
        |v| {
            if let Item::Claim { legacy_index, .. } = v.last_mut().unwrap() {
                *legacy_index = Some(0)
            }
        },
    ];
    for change in changes {
        let mut v = original.clone();
        change(&mut v);
        assert!(build(&registry, v).is_err())
    }
    let q = build(&registry, original).unwrap();
    assert!(q
        .qualify_record(
            &record("direct"),
            &mut Work::new(&mut || Err(SchemaError::Limit("cancelled")))
        )
        .is_err());
    assert!(decode_item::<Item>(br#"{"kind":"assignment","target":{"kind":"scope","extra":false},"mode":"append","bases":[]}"#).is_err());
}

#[test]
fn batch_membership_is_sealed_by_local_families_and_unique_record_keys() {
    let registry = registry();
    let member = items()
        .into_iter()
        .find(|i| matches!(i, Item::BatchMember { .. }))
        .unwrap();
    let mut data = items();
    data.push(member);
    assert!(build(&registry, data).is_err());
    for bad in ["missing-batch", "external-record", "missing-record"] {
        let mut data = items();
        let Item::BatchMember { record, batch_id } = data
            .iter_mut()
            .find(|i| matches!(i, Item::BatchMember { .. }))
            .unwrap()
        else {
            unreachable!()
        };
        match bad {
            "missing-batch" => *batch_id = "missing".into(),
            "external-record" => record.scope = "foreign".into(),
            _ => record.id = "missing".into(),
        }
        assert!(build(&registry, data).is_err());
    }
}
#[test]
fn historical_index_binds_to_verified_domain_and_preserves_unknown_run_fields() {
    let registry = registry();
    let runs = [RunProvenance {
        run_id: None,
        version: None,
        producer: None,
        inputs: None,
        options: None,
    }];
    let old = [CoverageClaim {
        scope: "S".into(),
        definition: definition(),
        domain: "producer-v0/all-methods".into(),
        coverage: Coverage::Complete,
        conditions: BTreeMap::from([("env".into(), "prod".into())]),
    }];
    let mut data: Vec<Item> = include_str!("fixtures/qualification_legacy.jsonl")
        .lines()
        .map(|l| decode_item(l.as_bytes()).unwrap())
        .collect();
    let inputs = || Inputs {
        scope: "S",
        registry: &registry,
        runs: &runs,
        coverage: &old,
        resolver: &Source,
    };
    let q = Qualification::compile(inputs(), data.clone(), &mut Work::new(&mut || Ok(()))).unwrap();
    assert!(cover(&q, "all").closed());
    assert_eq!(q.run(&key("legacy")), Some(&runs[0]));
    assert_eq!(
        q.claim_support("scope-complete", &mut Work::new(&mut || Ok(())))
            .unwrap(),
        Some(Support::Unknown)
    );
    let mut duplicate = data
        .iter()
        .find(|i| matches!(i, Item::Claim { .. }))
        .unwrap()
        .clone();
    if let Item::Claim { id, domain, .. } = &mut duplicate {
        *id = "second".into();
        *domain = "left".into();
    }
    let mut mismatched = data.clone();
    mismatched.push(duplicate);
    assert!(Qualification::compile(inputs(), mismatched, &mut Work::new(&mut || Ok(()))).is_err());
    for i in &mut data {
        if let Item::Claim { legacy_domain, .. } = i {
            *legacy_domain = Some("other historical domain".into())
        }
    }
    assert!(Qualification::compile(inputs(), data, &mut Work::new(&mut || Ok(()))).is_err());
}
#[test]
fn typed_coverage_premise_needs_evidence_and_dangling_refs_fail() {
    let registry = registry();
    let mut data = items();
    let Item::Basis {
        source: Basis::Derived { premises, .. },
        ..
    } = &mut data[4]
    else {
        unreachable!()
    };
    *premises = vec![Premise::Coverage {
        reference: key("method-partial"),
    }];
    assert_eq!(
        evidence(&build(&registry, data.clone()).unwrap(), "derived").support,
        Support::Grounded
    );
    let claim = data
        .iter_mut()
        .find(|i| matches!(i,Item::Claim{id,..} if id=="method-partial"))
        .unwrap();
    let Item::Claim { bases, .. } = claim else {
        unreachable!()
    };
    bases.clear();
    assert_eq!(
        evidence(&build(&registry, data.clone()).unwrap(), "derived").support,
        Support::Unknown
    );
    data.retain(|i| !matches!(i,Item::Claim{id,..} if id=="method-partial"));
    assert!(build(&registry, data).is_err());
}
#[test]
fn qualification_wire_is_bounded_and_rejects_ambiguous_map_keys() {
    for i in items() {
        assert_eq!(decode_item::<Item>(&encode_item(&i).unwrap()).unwrap(), i);
    }
    let mut i = items().remove(2);
    let Item::Basis {
        source: Basis::Direct {
            locator: Some(l), ..
        },
        ..
    } = &mut i
    else {
        unreachable!()
    };
    l.details
        .roles
        .insert("text".into(), Value::String("x".repeat(MAX_WIRE_BYTES)));
    assert!(encode_item(&i).is_err());
    let invalid = FIXTURE
        .lines()
        .last()
        .unwrap()
        .replace("\"env\":\"prod\"", "\"env\":\"a\",\"env\":\"b\"");
    assert!(decode_item::<Item>(invalid.as_bytes()).is_err());
}

#[test]
fn named_anchors_follow_declared_multiset_semantics() {
    let id = definition();
    let registry = Registry::new([Definition {
        id: id.clone(),
        meaning: "Bag".into(),
        identity: vec![],
        dependencies: Default::default(),
        roles: BTreeMap::from([(
            "bag".into(),
            Role {
                required: true,
                value_type: ValueType::List {
                    element: Box::new(ValueType::String),
                    ordered: false,
                    allow_duplicates: true,
                },
            },
        )]),
    }])
    .unwrap();
    let anchor = |values: &[&str]| DomainKey::Named {
        key: TypedRoles {
            definition: id.clone(),
            roles: BTreeMap::from([(
                "bag".into(),
                Value::List(values.iter().map(|v| Value::String((*v).into())).collect()),
            )]),
        },
    };
    let input = vec![
        Item::Domain {
            id: "all".into(),
            key: DomainKey::Scope,
            parent: None,
            split: None,
        },
        Item::Domain {
            id: "bag".into(),
            key: anchor(&["x", "x", "y"]),
            parent: Some("all".into()),
            split: None,
        },
    ];
    let q = build(&registry, input.clone()).unwrap();
    assert_eq!(q.domain_id(&anchor(&["y", "x", "x"])).unwrap(), Some("bag"));
    assert_eq!(q.domain_id(&anchor(&["x", "y"])).unwrap(), None);
    let mut dup = input;
    dup.push(Item::Domain {
        id: "other".into(),
        key: anchor(&["y", "x", "x"]),
        parent: Some("all".into()),
        split: None,
    });
    assert!(build(&registry, dup).is_err());
}
#[test]
fn external_basis_resolution_propagates_the_query_work_callback() {
    struct External;
    impl ReferenceResolver for External {
        fn has_record(&self, r: &RecordRef) -> bool {
            Source.has_record(r)
        }
        fn has_node(&self, _: &str, _: u32) -> bool {
            false
        }
    }
    impl Resolver for External {
        fn has_external_basis(&self, key: &Key) -> bool {
            key.scope == "dependency" && key.id == "basis"
        }
        fn external_basis_support(
            &self,
            _: &Key,
            work: &mut Work<'_>,
        ) -> Result<Support, SchemaError> {
            work.tick()?;
            Ok(Support::Grounded)
        }
    }
    let reg = registry();
    let q = Qualification::compile(
        Inputs {
            scope: "S",
            registry: &reg,
            runs: &[],
            coverage: &[],
            resolver: &External,
        },
        [Item::Assignment {
            target: Target::Scope,
            mode: Mode::Append,
            bases: vec![Key {
                scope: "dependency".into(),
                id: "basis".into(),
            }],
        }],
        &mut Work::new(&mut || Ok(())),
    )
    .unwrap();
    let mut ticks = 0;
    let result = q
        .qualify_record(
            &record("direct"),
            &mut Work::new(&mut || {
                ticks += 1;
                Ok(())
            }),
        )
        .unwrap();
    assert_eq!(result.support, Support::Grounded);
    let mut left = ticks - 1;
    assert!(q
        .qualify_record(
            &record("direct"),
            &mut Work::new(&mut || {
                if left == 0 {
                    return Err(SchemaError::Limit("cancelled"));
                }
                left -= 1;
                Ok(())
            })
        )
        .is_err());
}
