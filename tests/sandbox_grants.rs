use super::shell_grants;

#[test]
fn a_shell_plugin_gets_only_the_globals_its_grants_name() {
    assert!(shell_grants(Some("org.lunox.shell"), Some("workspaces"), "workspaces"));
    assert!(shell_grants(Some("org.lunox.shell"), Some("osd,workspaces"), "workspaces"));
    assert!(!shell_grants(Some("org.lunox.shell"), Some("osd"), "workspaces"));
    assert!(!shell_grants(Some("org.lunox.shell"), Some(""), "workspaces"));
    assert!(!shell_grants(Some("org.lunox.shell"), None, "workspaces"));
}

#[test]
fn other_sandboxes_cannot_claim_shell_grants() {
    assert!(!shell_grants(Some("org.flatpak"), Some("workspaces"), "workspaces"));
    assert!(!shell_grants(None, Some("workspaces"), "workspaces"));
}
