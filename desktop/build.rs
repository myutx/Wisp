const COMMANDS: &[&str] = &[
    "owner_status", "create_owner", "unlock", "lock", "snapshot", "scan",
    "pick_folder", "pick_files", "pick_ssh_key", "publisher_public_key", "create_publisher_key",
    "probe_fingerprint", "test_connection", "pick_game_icon", "remove_game_icon", "find_game_icons", "find_game_icon", "folder_rule", "remove_folder",
    "save_settings", "edit", "trash", "inspect", "publish", "transcode_capture", "unpublish", "retry",
    "retry_cleanup", "copy_link",
];

fn main() {
    let manifest = tauri_build::AppManifest::new().commands(COMMANDS);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("build Wisp application manifest");
}
