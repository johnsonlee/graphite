use super::*;

#[test]
fn ordinary_queries_have_no_new_default_work_limit() {
    let executor = Executor::new(Vec::new(), false);
    for _ in 0..100_000 {
        executor.tick().unwrap();
    }
    let result = executor.execute("RETURN 42 AS answer", Some(1)).unwrap();
    assert_eq!(result.columns, vec!["answer"]);
    assert_eq!(result.rows[0]["answer"].as_f64(), Some(42.0));
}

#[test]
fn child_maintenance_checks_share_work_and_preserve_parent_error_precedence() {
    let parent = CancelToken::new();
    let child = CancelToken::child_with_limits(parent.clone(), 60_000, 2);
    child.check().unwrap();
    child.check().unwrap();
    assert_eq!(child.check(), Err(CypherError::BudgetExceeded(2)));
    parent.cancel();
    assert_eq!(child.check(), Err(CypherError::Cancelled));

    let expired = CancelToken::child_with_limits(CancelToken::with_timeout(0), 60_000, 100);
    assert_eq!(expired.check(), Err(CypherError::Timeout(0)));
    let deadline = CancelToken::child_with_limits(CancelToken::new(), 0, 100);
    assert_eq!(deadline.check(), Err(CypherError::Timeout(0)));
}

#[test]
fn concurrent_maintenance_checks_accept_exactly_the_shared_work_limit() {
    let token = CancelToken::child_with_limits(CancelToken::new(), 60_000, 64);
    let accepted = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            let token = &token;
            let accepted = &accepted;
            scope.spawn(move || {
                for _ in 0..16 {
                    match token.check() {
                        Ok(()) => {
                            accepted.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(error) => assert_eq!(error, CypherError::BudgetExceeded(64)),
                    }
                }
            });
        }
    });
    assert_eq!(accepted.load(Ordering::Relaxed), 64);
    assert_eq!(token.check(), Err(CypherError::BudgetExceeded(64)));
}

#[test]
fn maintenance_work_counter_never_wraps_and_zero_budget_accepts_no_work() {
    let zero = CancelToken::child_with_limits(CancelToken::new(), 60_000, 0);
    for _ in 0..2 {
        assert_eq!(zero.check(), Err(CypherError::BudgetExceeded(0)));
    }

    let last = CancelToken::child_with_limits(CancelToken::new(), 60_000, u64::MAX);
    last.work
        .as_ref()
        .unwrap()
        .consumed
        .store(u64::MAX - 1, Ordering::Relaxed);
    last.check().unwrap();
    for _ in 0..2 {
        assert_eq!(last.check(), Err(CypherError::BudgetExceeded(u64::MAX)));
    }
    assert_eq!(
        last.work.as_ref().unwrap().consumed.load(Ordering::Relaxed),
        u64::MAX
    );
}

const ITEMS: u64 = 4096;
const COUNT: &str = "UNWIND $xs AS x RETURN count(*) AS total";

fn prebound_list() -> Executor {
    Executor::new(Vec::new(), false).with_params(
        [(
            "xs".into(),
            Value::list(vec![Value::Int(7); ITEMS as usize]),
        )]
        .into(),
    )
}

#[test]
fn generic_unwind_charges_expansion_and_ungrouped_count_separately() {
    // The first limit runs out while expanding. The second covers all of
    // expansion and setup, but cannot also count the entire batch.
    for budget in [ITEMS / 2, ITEMS + ITEMS / 2] {
        let token = CancelToken::child_with_limits(CancelToken::new(), 60_000, budget);
        let ex = prebound_list().with_cancel(token);
        assert_eq!(
            ex.execute(COUNT, None).unwrap_err(),
            CypherError::BudgetExceeded(budget)
        );
    }
}

#[test]
fn generic_unwind_polls_inside_both_loops_without_a_work_limit() {
    // Trigger after each phase has begun, away from the 1024-tick poll boundary.
    for trigger in [256, ITEMS + 256] {
        let mut ex = prebound_list();
        ex.cancel_at_tick = Some(trigger);
        assert_eq!(ex.execute(COUNT, None).unwrap_err(), CypherError::Cancelled);
        let ticks = ex.poll.load(Ordering::Relaxed);
        assert!(
            (trigger + 1..=trigger + 1024).contains(&ticks),
            "{trigger}: {ticks}"
        );
    }
}

#[test]
fn generic_unwind_counts_every_element_with_sufficient_or_unlimited_work() {
    for token in [
        CancelToken::new(),
        CancelToken::child_with_limits(CancelToken::new(), 60_000, 3 * ITEMS),
    ] {
        let result = prebound_list()
            .with_cancel(token)
            .execute(COUNT, None)
            .unwrap();
        assert_eq!(result.columns, ["total"]);
        assert_eq!(result.rows.len(), 1);
        assert_eq!(result.rows[0]["total"].as_f64(), Some(ITEMS as f64));
    }
}

const GROUPS: i64 = 4097;
const GROUPED: &str = "UNWIND $xs AS x RETURN x, count(*) AS n";

fn distinct_groups() -> Executor {
    let xs = Value::list((0..GROUPS).map(Value::Int).collect());
    Executor::new(Vec::new(), false).with_params([("xs".into(), xs)].into())
}

#[test]
fn generic_unwind_group_output_polls_within_one_interval() {
    let mut ex = distinct_groups();
    // Just after the 8192-tick poll, as the last input is grouped.
    let trigger = 8193;
    ex.cancel_at_tick = Some(trigger);
    assert_eq!(
        ex.execute(GROUPED, None).unwrap_err(),
        CypherError::Cancelled
    );
    let ticks = ex.poll.load(Ordering::Relaxed);
    assert!((trigger + 1..=trigger + 1024).contains(&ticks), "{ticks}");
}

#[test]
fn generic_unwind_group_output_charges_each_emitted_group() {
    // Enough for expansion and grouping, but only part of output.
    let budget = 10_240;
    let limited = CancelToken::child_with_limits(CancelToken::new(), 60_000, budget);
    assert_eq!(
        distinct_groups()
            .with_cancel(limited)
            .execute(GROUPED, None)
            .unwrap_err(),
        CypherError::BudgetExceeded(budget)
    );
    for token in [
        CancelToken::new(),
        CancelToken::child_with_limits(CancelToken::new(), 60_000, 16_384),
    ] {
        let result = distinct_groups()
            .with_cancel(token)
            .execute(GROUPED, None)
            .unwrap();
        assert_eq!(result.columns, ["x", "n"]);
        assert_eq!(result.rows.len(), GROUPS as usize);
        for (x, row) in result.rows.iter().enumerate() {
            assert_eq!(row["x"].as_f64(), Some(x as f64));
            assert_eq!(row["n"].as_f64(), Some(1.0));
        }
    }
}

#[test]
fn shared_deadline_preserves_the_first_reason_across_workers() {
    for cancel_first in [false, true] {
        let token = CancelToken::with_timeout(0);
        if cancel_first {
            token.cancel();
        }
        let expected = if cancel_first {
            CypherError::Cancelled
        } else {
            CypherError::Timeout(0)
        };
        let child = CancelToken::child_with_limits(token.clone(), 0, 0);
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    start.wait();
                    assert_eq!(child.check().unwrap_err(), expected);
                    assert_eq!(child.check_wait().unwrap_err(), expected);
                    token.cancel();
                    assert_eq!(token.check().unwrap_err(), expected);
                });
            }
        });
        assert_eq!(
            child
                .work
                .as_ref()
                .unwrap()
                .consumed
                .load(Ordering::Relaxed),
            0
        );
        assert!(!child.is_cancelled());
    }
}

#[test]
fn unrepresentable_deadline_keeps_the_immediate_timeout_fallback() {
    let ms = u64::MAX;
    let representable = Instant::now()
        .checked_add(std::time::Duration::from_millis(ms))
        .is_some();
    for token in [
        CancelToken::with_timeout(ms),
        CancelToken::child_with_limits(CancelToken::new(), ms, 1),
    ] {
        if representable {
            token.check().unwrap();
        } else {
            assert_eq!(token.check(), Err(CypherError::Timeout(ms)));
        }
    }
}
