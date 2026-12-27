use super::{EditCursor, PersistentVec};

#[test]
fn readers_track_edits_independently_across_snapshots_and_forks() {
    let mut cursor = EditCursor::default();
    let mut items = (0..100).collect::<PersistentVec<_>>();
    assert_eq!(items.read_changes(&mut cursor), Some(0));
    let original = items.clone();
    assert_eq!(items.changed_since(&original), None);

    items.set(99, 100);
    items.remove(94);
    items.push(101);
    assert_eq!(items.read_changes(&mut cursor), Some(94));
    assert_eq!(items.read_changes(&mut cursor), None);
    assert_eq!(items.changed_since(&original), Some(94));

    let mut branch = items.clone();
    items.set(99, 102);
    assert_eq!(items.read_changes(&mut cursor), Some(99));
    assert_eq!(items.changed_since(&original), Some(0));
    assert_eq!(items.changed_since(&branch), Some(99));
    branch.insert(70, 103);
    assert_eq!(branch.changed_since(&items), Some(0));
    assert_eq!(branch.read_changes(&mut cursor), Some(0));

    branch.extend([104, 105]);
    assert_eq!(branch.read_changes(&mut cursor), Some(101));
    branch.clear();
    assert_eq!(branch.read_changes(&mut cursor), Some(0));
}

#[test]
fn seeking_into_a_spliced_tree_visits_exactly_the_suffix() {
    let mut items = (0..256).collect::<PersistentVec<_>>();
    items.splice(60..74, [800, 801]);
    let all: Vec<_> = items.iter().copied().collect();
    for start in 0..=items.len() {
        assert!(items.iter_from(start).eq(&all[start..]));
    }
    items.clear();
    assert!(items.iter_from(0).next().is_none());
}

#[test]
fn editing_a_clone_preserves_the_original_snapshot() {
    let original = (0..100).collect::<PersistentVec<_>>();
    let mut changed = original.clone();
    changed.set(99, 199);
    assert_eq!(changed.last(), Some(&199));
    changed.splice(98..100, [200, 201, 202]);

    assert_eq!(
        original.iter().copied().collect::<Vec<_>>(),
        (0..100).collect::<Vec<_>>()
    );
    assert_eq!(changed.len(), 101);
    assert_eq!(changed[97], 97);
    assert_eq!(changed[98], 200);
    assert_eq!(changed[100], 202);
}
