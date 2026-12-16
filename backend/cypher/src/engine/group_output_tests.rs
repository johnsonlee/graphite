//! The group output of an aggregation against the implementation it replaced: every
//! group cloned its first row, inserted its aggregates under their placeholder names,
//! filled the output row by insertion and copied that row back into the scope, whatever
//! the items needed. The reference below is that implementation, kept word for word.

use super::*;
use crate::CypherDialect;

fn reference(
    ev: &Evaluator,
    rows: Vec<Row>,
    items: &[ReturnItem],
    order: Option<&[OrderItem]>,
) -> CypherResult<Vec<Row>> {
    // Keep the reference on the original vector path even for count(*).
    struct GroupAcc {
        first_row: Row,
        group_values: Vec<Value>,
        agg_states: Vec<AggregateState>,
    }
    let plan = AggPlan::new(items, order, ev.context().dialect())?;
    let mut groups: IndexMap<Vec<Key>, GroupAcc> = IndexMap::new();
    for row in rows {
        let mut keyv = Vec::with_capacity(plan.group_exprs.len());
        let mut vals = Vec::with_capacity(plan.group_exprs.len());
        for e in &plan.group_exprs {
            let v = ev.eval(e, &row)?;
            keyv.push(value_key(&v));
            vals.push(v);
        }
        let acc = groups.entry(keyv).or_insert_with(|| GroupAcc {
            first_row: row.clone(),
            group_values: vals,
            agg_states: plan.general_states(),
        });
        let weight = row_weight(&row);
        for (ai, agg) in plan.aggs.iter().enumerate() {
            let v = match &agg.arg {
                Some(e) => ev.eval(e, &row)?,
                None => star_input(agg, &row),
            };
            acc.agg_states[ai].push(v, weight);
        }
        merge_provenance(&mut acc.first_row, &row);
    }
    let plan = &plan;
    let columns: Vec<String> = items.iter().map(|it| it.column_name()).collect();
    let mut out = Vec::with_capacity(groups.len());
    let compute = |acc: GroupAcc| -> CypherResult<Row> {
        let mut tmp = acc.first_row.clone();
        for (ai, (agg, state)) in plan.aggs.iter().zip(acc.agg_states).enumerate() {
            let percentile = agg
                .percentile
                .as_ref()
                .map(|expr| ev.eval(expr, &acc.first_row))
                .transpose()?;
            let value = state.finish(agg, percentile.as_ref())?;
            tmp.insert(format!("{AGG_PLACEHOLDER_PREFIX}{ai}"), value);
        }
        let mut row = Row::new();
        let mut gi = 0;
        for (idx, it) in items.iter().enumerate() {
            let v = if aggregation_in_mode(&it.expr, plan.dialect) {
                ev.eval(&plan.rewritten[idx], &tmp)?
            } else {
                let v = acc.group_values[gi].clone();
                gi += 1;
                v
            };
            row.insert(columns[idx].clone(), v);
        }
        if let Some(p) = acc.first_row.get(INTERNAL_PROVENANCE_KEY) {
            row.insert(INTERNAL_PROVENANCE_KEY.to_string(), p.clone());
        }
        tmp.extend(row.iter().map(|(key, value)| (key.clone(), value.clone())));
        stash_order_values(
            ev,
            &tmp,
            &mut row,
            plan.rewritten_order.as_deref(),
            &columns,
        )?;
        Ok(row)
    };
    if groups.is_empty() && plan.group_exprs.is_empty() {
        let acc = GroupAcc {
            first_row: Row::new(),
            group_values: vec![],
            agg_states: plan.general_states(),
        };
        out.push(compute(acc)?);
        return Ok(out);
    }
    for (_, acc) in groups {
        out.push(compute(acc)?);
    }
    Ok(out)
}

/// Rows of two bindings in several states of provenance and weight: none, one graph,
/// several graphs in order, a list out of order, a list that names a graph twice, a
/// list that holds something other than an id, and a value that is no list.
fn inputs() -> Vec<(&'static str, Vec<Row>)> {
    let base = |k: &str, v: i64| -> Row {
        Row::from([("k".into(), Value::str(k)), ("v".into(), Value::Int(v))])
    };
    let data = [
        ("b", 3),
        ("a", 1),
        ("b", 5),
        ("c", 2),
        ("a", 1),
        ("b", 4),
        ("a", 9),
    ];
    let plain: Vec<Row> = data.iter().map(|(k, v)| base(k, *v)).collect();
    let traced = |graphs: &[&[&str]]| -> Vec<Row> {
        data.iter()
            .enumerate()
            .map(|(at, (k, v))| {
                let mut row = base(k, *v);
                for graph in graphs[at % graphs.len()] {
                    add_provenance_id(&mut row, Arc::from(*graph));
                }
                row
            })
            .collect()
    };
    let raw = |lists: &[Value]| -> Vec<Row> {
        data.iter()
            .enumerate()
            .map(|(at, (k, v))| {
                let mut row = base(k, *v);
                row.insert(
                    INTERNAL_PROVENANCE_KEY.into(),
                    lists[at % lists.len()].clone(),
                );
                row
            })
            .collect()
    };
    let ids = |ids: &[&str]| Value::list(ids.iter().map(|id| Value::str(*id)).collect());
    let weighted: Vec<Row> = traced(&[&["g1"], &["g2"]])
        .into_iter()
        .enumerate()
        .map(|(at, mut row)| {
            row.insert(INTERNAL_WEIGHT_KEY.into(), Value::Int(1 + at as i64 % 3));
            row
        })
        .collect();
    vec![
        ("no rows", vec![]),
        ("no provenance", plain),
        ("one graph", traced(&[&["g1"]])),
        (
            "graphs in order",
            traced(&[&["g1", "g3"], &["g2"], &["g1"]]),
        ),
        ("weighted", weighted),
        // The odd list is the second of each pair, so that the group of one row (the
        // fourth row) opens with it and no later row of the group merges over it.
        ("out of order", raw(&[ids(&["g3"]), ids(&["g2", "g1"])])),
        ("named twice", raw(&[ids(&["g0"]), ids(&["g1", "g1"])])),
        (
            "not an id",
            raw(&[
                ids(&["g1"]),
                Value::list(vec![Value::str("g1"), Value::Int(7), Value::str("g0")]),
            ]),
        ),
        ("not a list", raw(&[ids(&["g4"]), Value::Int(7)])),
    ]
}

/// A RETURN clause's items and the ORDER BY after it.
fn clause(text: &str, dialect: CypherDialect) -> (Vec<ReturnItem>, Option<Vec<OrderItem>>) {
    let clauses = crate::parser::parse_cached_with_dialect(text, dialect).unwrap();
    let Clause::Return {
        items: Some(items), ..
    } = &clauses[0]
    else {
        panic!("{text}")
    };
    (
        items.clone(),
        next_order_by(&clauses[1..]).map(<[OrderItem]>::to_vec),
    )
}

fn rendered(result: &CypherResult<Vec<Row>>) -> String {
    match result {
        Ok(rows) => format!("{rows:?}"),
        Err(error) => format!("error: {error}"),
    }
}

const QUERIES: [&str; 20] = [
    "RETURN k, CoUnT(*) AS total",
    "RETURN count(*) AS n",
    "RETURN k, count(*) + 1 AS n",
    "RETURN k, count(v) AS n",
    // Keys and bare aggregates: nothing reads the first row.
    "RETURN k, count(*) AS n, sum(v) AS s",
    "RETURN count(*) AS n, k, collect(v) AS vs, count(DISTINCT v) AS d, min(v) AS lo, max(v) AS hi",
    "RETURN count(*) AS n, collect(k) AS ks",
    "RETURN k, count(*) AS n ORDER BY n DESC, k",
    // An expression around an aggregate reads the scope.
    "RETURN k, count(*) + 1 AS n, sum(v) AS s",
    "RETURN k, sum(v) * count(*) AS product, toString(count(*)) + k AS label",
    "RETURN count(*) + count(v) AS twice",
    // An ORDER BY key that is not a column is stashed from the scope.
    "RETURN k AS key, count(*) AS n ORDER BY k DESC",
    "RETURN k, count(*) AS n ORDER BY n + size(k), k",
    "RETURN k, count(*) AS n ORDER BY v",
    "RETURN k, count(*) AS n ORDER BY sum(v) DESC",
    // The percentile's argument is read from the first row.
    "RETURN k, percentileCont(v, 0.5) AS p, percentileDisc(v, 0.9) AS q",
    // A column named twice is one key; the later item's value stays.
    "RETURN k AS x, count(*) AS x",
    "RETURN count(*) AS x, k AS x, sum(v) AS y",
    // Errors are the same error.
    "RETURN k, sum(k) AS s",
    "RETURN k, percentileCont(v, 2) AS p",
];

#[test]
fn group_output_is_what_the_replaced_implementation_wrote() {
    let mut compared = 0;
    let mut distinct = std::collections::HashSet::new();
    for dialect in [CypherDialect::Graphite, CypherDialect::OpenCypherM23] {
        let ex = Executor::new(vec![], true).with_dialect(dialect);
        let ev = Evaluator::new(&ex, &ex.params);
        for text in QUERIES {
            let (items, order) = clause(text, dialect);
            for (name, rows) in inputs() {
                let expected = reference(&ev, rows.clone(), &items, order.as_deref());
                let actual =
                    project(&ev, rows, Some(&items), false, order.as_deref()).map(|(_, rows)| rows);
                assert_eq!(
                    rendered(&actual),
                    rendered(&expected),
                    "{dialect:?} {text} over {name}"
                );
                compared += 1;
                distinct.insert(rendered(&expected));
            }
        }
    }
    assert_eq!(compared, 2 * QUERIES.len() * inputs().len());
    // The comparison is not of one answer with itself: the cases differ, and some fail.
    assert!(distinct.len() > 150, "{}", distinct.len());
    assert!(distinct.iter().any(|result| result.starts_with("error: ")));
}

/// The shapes the output distinguishes, read off the plan rather than off an answer.
#[test]
fn only_what_reads_the_scope_asks_for_it() {
    let shape = |text: &str, dialect: CypherDialect| {
        let (items, order) = clause(text, dialect);
        let plan = AggPlan::new(&items, order.as_deref(), dialect).unwrap();
        let columns: Vec<String> = items.iter().map(|it| it.column_name()).collect();
        let output = GroupOutput::new(&plan, &items, &columns);
        (
            output.needs_scope,
            output.stash_order.is_some(),
            output.direct.clone(),
            output.slots.clone(),
            output.plain.len(),
            output.provenance_slot,
        )
    };
    let graphite = CypherDialect::Graphite;
    assert_eq!(
        shape("RETURN k, count(*) AS n, sum(v) AS s", graphite),
        (
            false,
            false,
            vec![None, Some(0), Some(1)],
            vec![0, 1, 2],
            3,
            3
        )
    );
    assert_eq!(
        shape("RETURN k, count(*) AS n ORDER BY n DESC, k", graphite),
        (false, false, vec![None, Some(0)], vec![0, 1], 2, 2)
    );
    // The Graphite dialect refuses an expression around an aggregate; the standard one
    // evaluates it against the scope.
    assert_eq!(
        shape("RETURN k, count(*) + 1 AS n", CypherDialect::OpenCypherM23),
        (true, false, vec![None, None], vec![0, 1], 2, 2)
    );
    assert_eq!(
        shape("RETURN k AS key, count(*) AS n ORDER BY k", graphite),
        (true, true, vec![None, Some(0)], vec![0, 1], 2, 2)
    );
    assert_eq!(
        shape("RETURN k AS x, count(*) AS x", graphite),
        (false, false, vec![None, Some(0)], vec![0, 0], 1, 1)
    );
    // The standard dialect aggregates inside ORDER BY: the key is no column.
    assert_eq!(
        shape(
            "RETURN k, count(*) AS n ORDER BY sum(v)",
            CypherDialect::OpenCypherM23
        ),
        (true, true, vec![None, Some(0)], vec![0, 1], 2, 2)
    );
}

/// A group keeps the row that opened it instead of a copy exactly when merging that
/// row's provenance into the copy would have changed nothing.
#[test]
fn a_first_row_is_kept_only_when_its_provenance_is_in_order() {
    let row = |provenance: Option<Value>| {
        let mut row = Row::from([("k".into(), Value::Int(1))]);
        if let Some(provenance) = provenance {
            row.insert(INTERNAL_PROVENANCE_KEY.into(), provenance);
        }
        row
    };
    let ids = |ids: &[&str]| Value::list(ids.iter().map(|id| Value::str(*id)).collect());
    for (provenance, in_order) in [
        (None, true),
        (Some(ids(&[])), true),
        (Some(ids(&["a"])), true),
        (Some(ids(&["a", "b", "c"])), true),
        (Some(Value::Int(3)), true),
        (Some(ids(&["b", "a"])), false),
        (Some(ids(&["a", "a"])), false),
        (Some(Value::list(vec![Value::Int(1)])), false),
        (Some(Value::list(vec![Value::str("a"), Value::Null])), false),
    ] {
        let row = row(provenance);
        assert_eq!(provenance_in_order(&row), in_order, "{row:?}");
        let mut copy = row.clone();
        merge_provenance(&mut copy, &row);
        if in_order {
            assert_eq!(format!("{copy:?}"), format!("{row:?}"));
        }
    }
    // The states the predicate refuses are ones in which the merge does change the copy.
    let unordered = row(Some(ids(&["b", "a"])));
    let mut copy = unordered.clone();
    merge_provenance(&mut copy, &unordered);
    assert_ne!(format!("{copy:?}"), format!("{unordered:?}"));
}

#[test]
fn only_lone_count_star_uses_inline_state() {
    for dialect in [CypherDialect::Graphite, CypherDialect::OpenCypherM23] {
        for (text, inline) in [
            ("RETURN k, CoUnT(*) AS n", true),
            ("RETURN count(v)", false),
            ("RETURN count(DISTINCT v)", false),
            ("RETURN count(*), sum(v)", false),
            // Only M23 adds the ORDER BY aggregate to this plan.
            (
                "RETURN k, count(*) AS n ORDER BY sum(v)",
                dialect == CypherDialect::Graphite,
            ),
        ] {
            let (items, order) = clause(text, dialect);
            let plan = AggPlan::new(&items, order.as_deref(), dialect).unwrap();
            assert_eq!(
                matches!(plan.states(), GroupStates::CountStar(_)),
                inline,
                "{text}"
            );
        }
    }
}
