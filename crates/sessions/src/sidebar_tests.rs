use super::*;

#[test]
fn archived_beats_pins_and_pins_beat_working_even_in_project_mode() {
    let rows = [
        Placement {
            pin: Some(1),
            working: Some(3),
            ..Default::default()
        },
        Placement {
            filed: true,
            working: Some(2),
            ..Default::default()
        },
        Placement {
            working: Some(1),
            ..Default::default()
        },
        Placement {
            archived: true,
            pin: Some(2),
            working: Some(0),
            ..Default::default()
        },
        Placement {
            pin: Some(0),
            ..Default::default()
        },
        Placement {
            working: Some(0),
            ..Default::default()
        },
        Placement::default(),
    ];
    let flat = Sections::split(0..rows.len(), false, |i| rows[*i]);
    assert_eq!(flat.pinned, [4, 0]);
    assert_eq!(flat.active, [1, 6]);
    assert_eq!(flat.working, [5, 2]);
    assert_eq!(flat.archived, [3]);

    let grouped = Sections::split(0..rows.len(), true, |i| rows[*i]);
    assert_eq!(grouped.pinned, [4, 0]);
    assert_eq!(grouped.active, [1, 2, 5, 6]);
    assert!(grouped.working.is_empty());
    assert_eq!(grouped.archived, [3]);
}

#[test]
fn project_order_preserves_manual_moves_and_returning_chats() {
    let mut order = SessionOrder::default();
    assert!(order.move_relative(1, 4, true, 1..=4));
    assert!(order.return_to_top(2, 4));
    let mut rows = vec![1, 2, 3, 4];
    rows.sort_by_key(|id| order.active_key(*id, false));
    assert_eq!(rows, [2, 4, 1, 3]);
    let grouped = project_groups(rows, |id| id % 2, |project, _| (*project == 1).then_some(0));
    assert_eq!(grouped, [(1, vec![1, 3]), (0, vec![2, 4])]);
}
