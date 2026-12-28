//! 后台 IPC 事件订阅任务：有界退避重连，向前端推送连接态与离散状态事件。

use keybridge_ipc::{Event, Subscription};
use serde::Serialize;
use std::{sync::Arc, time::Duration};
use tauri::{AppHandle, Emitter};
use tokio::sync::Notify;

pub const CONNECTION_EVENT: &str = "keybridge://connection";
pub const DAEMON_EVENT: &str = "keybridge://daemon-event";

#[derive(Clone, Debug, Serialize)]
pub struct ConnectionPayload {
    pub connected: bool,
    pub endpoint: String,
    pub reason: Option<String>,
}

pub fn spawn_event_listener(app: AppHandle, endpoint: String, reconnect: Arc<Notify>) {
    tauri::async_runtime::spawn(async move {
        let mut backoff = Duration::from_millis(500);
        let max_backoff = Duration::from_secs(3);

        loop {
            match Subscription::connect(&endpoint).await {
                Ok(mut subscription) => {
                    backoff = Duration::from_millis(500);
                    let _ = app.emit(
                        CONNECTION_EVENT,
                        ConnectionPayload {
                            connected: true,
                            endpoint: endpoint.clone(),
                            reason: None,
                        },
                    );

                    loop {
                        tokio::select! {
                            _ = reconnect.notified() => {
                                break;
                            }
                            result = subscription.recv() => {
                                match result {
                                    Ok(event) => {
                                        let _ = app.emit(DAEMON_EVENT, event);
                                    }
                                    Err(err) => {
                                        let _ = app.emit(
                                            CONNECTION_EVENT,
                                            ConnectionPayload {
                                                connected: false,
                                                endpoint: endpoint.clone(),
                                                reason: Some(format!("事件连接已断开：{err}")),
                                            },
                                        );
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                Err(err) => {
                    let _ = app.emit(
                        CONNECTION_EVENT,
                        ConnectionPayload {
                            connected: false,
                            endpoint: endpoint.clone(),
                            reason: Some(format!("未连接到服务：{err}")),
                        },
                    );
                }
            }

            tokio::select! {
                _ = reconnect.notified() => {
                    backoff = Duration::from_millis(500);
                }
                _ = tokio::time::sleep(backoff) => {
                    backoff = (backoff * 2).min(max_backoff);
                }
            }
        }
    });
}

#[allow(dead_code)]
fn _assert_event_serializable(_: &Event) {}
