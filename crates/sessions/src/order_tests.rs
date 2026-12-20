use super::*;

fn active(order: &SessionOrder, count: i64) -> Vec<i64> {
    let mut ids = (1..=count)
        .filter(|id| !order.is_pinned(*id))
        .collect::<Vec<_>>();
    ids.sort_by_key(|id| order.active_key(*id, false));
    ids
}

#[test]
fn moves_use_the_drop_gap_and_only_change_the_dragged_rank() {
    for (source, target, after, expected) in [
        (4, 2, true, [3, 2, 4, 1]),
        (4, 1, true, [3, 2, 1, 4]),
        (1, 3, false, [4, 1, 3, 2]),
        (1, 4, false, [1, 4, 3, 2]),
    ] {
        let mut order = SessionOrder::default();
        assert!(order.move_relative(source, target, after, 1..=4));
        assert_eq!(order.active.keys().copied().collect::<Vec<_>>(), [source]);
        assert_eq!(active(&order, 4), expected);
    }
}

#[test]
fn moving_into_pins_and_back_keeps_the_active_rank_until_a_new_drop() {
    let mut order = SessionOrder::from_legacy(&[1, 3, 2]);
    assert!(order.set_pinned(2, true));
    assert!(order.move_relative(3, 2, true, 1..=4));
    assert!(order.move_relative(2, 3, true, 1..=4));
    assert_eq!(order.pins(), [3, 2]);
    assert!(!order.return_to_top(3, 4));
    assert!(order.set_pinned(3, false));
    assert_eq!(active(&order, 4), [4, 1, 3]);
    assert!(order.move_relative(2, 4, true, 1..=4));
    assert_eq!(active(&order, 4), [4, 2, 1, 3]);
}

#[test]
fn repeated_moves_into_the_same_gap_preserve_every_other_chat() {
    let mut order = SessionOrder::default();
    let mut expected = active(&order, 100);
    for id in 1..=95 {
        assert!(order.move_relative(id, 100, true, 1..=100));
        expected.retain(|other| *other != id);
        expected.insert(1, id);
        assert_eq!(active(&order, 100), expected);
    }
}

#[test]
fn invalid_and_redundant_moves_do_nothing() {
    let mut order = SessionOrder::default();
    assert!(!order.set_pinned(0, true));
    assert!(!order.return_to_top(-1, 4));
    assert!(!order.move_relative(3, 2, false, 1..=4));
    assert!(!order.move_relative(3, 3, false, 1..=4));
    assert_eq!(order, SessionOrder::default());
    assert!(order.set_pinned(2, true));
    assert!(!order.move_relative(2, 5, true, 1..=4));
    assert!(!order.move_relative(5, 2, false, 1..=4));
    assert_eq!(order.pins(), &[2]);
    // Dropping at the existing Active rank must still unpin a chat.
    assert!(order.move_relative(2, 1, false, 1..=4));
    assert_eq!(order, SessionOrder::default());
}
