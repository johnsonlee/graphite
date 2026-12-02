use super::SweepFrontier;

#[derive(Debug, PartialEq)]
enum Event {
    Next(usize, usize),
    Visit(usize, u32),
    Stop,
    Error,
}

// Separate linear oracle retains the former selector. The frontier variant uses
// the production helper, with distinguishable stream identities across swaps.
fn trace(
    values: &[&[u32]],
    heap: bool,
    stop_after: Option<usize>,
    fail_next: Option<(usize, usize)>,
) -> Vec<Event> {
    let mut events = Vec::new();
    let mut streams = Vec::new();
    for (identity, values) in values.iter().enumerate() {
        events.push(Event::Next(identity, 0));
        if let Some(&head) = values.first() {
            streams.push((identity, *values, 1, Some(head)));
        }
    }
    let mut frontier = SweepFrontier::new(streams.iter().map(|stream| stream.3));
    let mut consumed = 0;
    loop {
        let selected = if heap {
            frontier.first()
        } else {
            streams
                .iter()
                .enumerate()
                .filter_map(|(index, stream)| stream.3.map(|id| (id, index)))
                .min()
        };
        let Some((id, best)) = selected else { break };
        let (identity, values, cursor, head) = &mut streams[best];
        assert_eq!(head.take(), Some(id));
        events.push(Event::Visit(*identity, id));
        consumed += 1;
        if stop_after == Some(consumed) {
            events.push(Event::Stop);
            break;
        }
        events.push(Event::Next(*identity, *cursor));
        if fail_next == Some((*identity, *cursor)) {
            events.push(Event::Error);
            break;
        }
        *head = values.get(*cursor).copied();
        *cursor += 1;
        if let Some(id) = *head {
            if heap {
                frontier.replace_first(id, best);
            }
        } else {
            streams.swap_remove(best);
            if heap {
                frontier.rebuild(streams.iter().map(|stream| stream.3));
            }
        }
    }
    events
}

#[test]
fn sweep_frontier_tracks_current_indices_after_exhaustion() {
    let values: &[&[u32]] = &[&[1], &[5, 5], &[5, 4]];
    let actual = trace(values, true, None, None);
    assert_eq!(actual, trace(values, false, None, None));
    let visits: Vec<_> = actual
        .iter()
        .filter_map(|event| match event {
            Event::Visit(stream, id) => Some((*stream, *id)),
            _ => None,
        })
        .collect();
    assert_eq!(visits, [(0, 1), (2, 5), (2, 4), (1, 5), (1, 5)]);
}

#[test]
fn sweep_frontier_matches_linear_selection_for_ties_unsorted_and_empty_streams() {
    let patterns: &[&[u32]] = &[&[], &[0], &[5, 5], &[7, 2, 8], &[3, 6, 1], &[u32::MAX, 0]];
    assert_eq!(trace(&[], true, None, None), Vec::new());
    for a in patterns {
        assert_eq!(
            trace(&[a], true, None, None),
            trace(&[a], false, None, None)
        );
        for b in patterns {
            for c in patterns {
                let values = &[*a, *b, *c];
                assert_eq!(
                    trace(values, true, None, None),
                    trace(values, false, None, None)
                );
            }
        }
    }
}

#[test]
fn sweep_frontier_stops_without_advancing_the_consumed_head() {
    let values: &[&[u32]] = &[&[1], &[5, 5], &[5, 4]];
    for stop in 1..=5 {
        let actual = trace(values, true, Some(stop), None);
        assert_eq!(actual, trace(values, false, Some(stop), None));
        assert_eq!(actual.last(), Some(&Event::Stop));
        assert!(matches!(actual[actual.len() - 2], Event::Visit(_, _)));
    }
}

#[test]
fn sweep_frontier_preserves_next_error_prefix_at_swap_and_tie_boundaries() {
    let values: &[&[u32]] = &[&[1], &[5, 5], &[5, 4]];
    for failure in [(0, 1), (2, 1), (2, 2), (1, 1), (1, 2)] {
        let actual = trace(values, true, None, Some(failure));
        assert_eq!(actual, trace(values, false, None, Some(failure)));
        assert_eq!(actual.last(), Some(&Event::Error));
    }
}
