const COMMANDS: &[&str] = &[
    "owner_status", "create_owner", "unlock", "lock", "snapshot", "scan",
    "pick_folder", "pick_files", "pick_ssh_key", "folder_rule", "remove_folder",
    "save_settings", "edit", "trash", "inspect", "publish", "unpublish", "retry",
    "retry_cleanup", "copy_link",
];

fn main() {
    let manifest = tauri_build::AppManifest::new().commands(COMMANDS);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("build Wisp application manifest");
}
