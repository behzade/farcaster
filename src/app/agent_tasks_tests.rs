use super::*;

#[test]
fn task_resources_only_resolve_registered_names() {
    let task = OsStr::new("setup-relay");
    assert_eq!(
        resource(task, OsStr::new("install-relay.sh")),
        Some(include_bytes!("../../scripts/install-relay.sh").as_slice())
    );
    assert!(resource(task, OsStr::new("../install-relay.sh")).is_none());
    assert!(resource(OsStr::new("missing"), OsStr::new("install-relay.sh")).is_none());
}
