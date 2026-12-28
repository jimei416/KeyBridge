#![forbid(unsafe_code)]

pub mod bridge;
mod events;

use bridge::{
    ApplyOutcome, ConfigPayload, DaemonSnapshot, DocumentEditOutcome, DocumentParseOutcome,
    OpenSettingsOutcome, PermissionTarget, UiError, ValidateOutcome,
};
use keybridge_config::ConfigDocument;
use keybridge_ipc::{Capabilities, Permissions, Preview, Status};
use std::sync::Arc;
use tauri::{Manager, State};
use tokio::sync::Notify;

struct AppState {
    endpoint: String,
    reconnect: Arc<Notify>,
}

#[tauri::command]
async fn get_snapshot(state: State<'_, AppState>) -> Result<DaemonSnapshot, UiError> {
    bridge::get_snapshot(&state.endpoint).await
}

#[tauri::command]
async fn get_status(state: State<'_, AppState>) -> Result<Status, UiError> {
    bridge::get_status(&state.endpoint).await
}

#[tauri::command]
async fn get_capabilities(state: State<'_, AppState>) -> Result<Capabilities, UiError> {
    bridge::get_capabilities(&state.endpoint).await
}

#[tauri::command]
async fn get_permissions(state: State<'_, AppState>) -> Result<Permissions, UiError> {
    bridge::get_permissions(&state.endpoint).await
}

#[tauri::command]
async fn get_config(state: State<'_, AppState>) -> Result<ConfigPayload, UiError> {
    bridge::get_config(&state.endpoint).await
}

#[tauri::command]
async fn pause_daemon(state: State<'_, AppState>) -> Result<Status, UiError> {
    bridge::pause_daemon(&state.endpoint).await
}

#[tauri::command]
async fn resume_daemon(state: State<'_, AppState>) -> Result<Status, UiError> {
    bridge::resume_daemon(&state.endpoint).await
}

#[tauri::command]
async fn validate_config(
    state: State<'_, AppState>,
    source: String,
) -> Result<ValidateOutcome, UiError> {
    bridge::validate_config(&state.endpoint, source).await
}

#[tauri::command]
async fn apply_config(
    state: State<'_, AppState>,
    expected_revision: String,
    source: String,
) -> Result<ApplyOutcome, UiError> {
    bridge::apply_config(&state.endpoint, expected_revision, source).await
}

#[tauri::command]
async fn preview_rule(
    state: State<'_, AppState>,
    key: u16,
    modifiers: Vec<String>,
    app_id: Option<String>,
    source: Option<String>,
) -> Result<Preview, UiError> {
    bridge::preview_rule(&state.endpoint, key, modifiers, app_id, source).await
}

#[tauri::command]
fn parse_config_document(source: String) -> DocumentParseOutcome {
    bridge::parse_config_document(&source)
}

#[tauri::command]
fn apply_document_edit(
    original_source: String,
    document: ConfigDocument,
) -> Result<DocumentEditOutcome, UiError> {
    bridge::apply_document_edit(&original_source, &document)
}

#[tauri::command]
fn open_permission_settings(target: PermissionTarget) -> OpenSettingsOutcome {
    bridge::open_permission_settings(target)
}

#[tauri::command]
fn reconnect_events(state: State<'_, AppState>) {
    state.reconnect.notify_one();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let endpoint = bridge::resolve_endpoint();
    let reconnect = Arc::new(Notify::new());

    tauri::Builder::default()
        .manage(AppState {
            endpoint: endpoint.clone(),
            reconnect: Arc::clone(&reconnect),
        })
        .setup(move |app| {
            events::spawn_event_listener(app.handle().clone(), endpoint, reconnect);
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_focus();
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            get_status,
            get_capabilities,
            get_permissions,
            get_config,
            pause_daemon,
            resume_daemon,
            validate_config,
            apply_config,
            preview_rule,
            parse_config_document,
            apply_document_edit,
            open_permission_settings,
            reconnect_events,
        ])
        .run(tauri::generate_context!())
        .expect("error while running KeyBridge UI");
}
