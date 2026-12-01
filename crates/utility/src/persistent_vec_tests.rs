use super::PersistentVec;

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
