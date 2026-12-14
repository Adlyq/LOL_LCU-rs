//! LCU WebSocket 事件循环与订阅分发
//!
//! 架构：
//! - `WsLoop` 持有一个 `tokio::sync::broadcast` channel。
//! - `spawn_ws_loop()` 在后台任务中读取 WebSocket 消息，解析为 `LcuNotification` 后广播。

use native_tls::TlsConnector;
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::handshake::client;
use tokio_tungstenite::tungstenite::handshake::client::Request;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async_tls_with_config, Connector};
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, trace, warn};

use super::connection::LcuCredentials;
use crate::lcu::dto::LcuNotification;

pub struct WsHandle {
    pub tx: broadcast::Sender<LcuNotification>,
    _task: JoinHandle<()>,
}

impl WsHandle {
    pub fn subscribe(&self) -> broadcast::Receiver<LcuNotification> {
        self.tx.subscribe()
    }
}

pub async fn spawn_ws_loop(
    credentials: &LcuCredentials,
    shutdown: CancellationToken,
) -> anyhow::Result<WsHandle> {
    use futures_util::sink::SinkExt;
    use futures_util::stream::StreamExt;

    let (tx, _) = broadcast::channel(1024);
    let tx_c = tx.clone();
    let url = format!("wss://127.0.0.1:{}", credentials.port);
    let auth_header = credentials.auth_header.clone();
    let port = credentials.port;

    // 构建带有认证信息和完整握手头信息的请求
    let request = Request::builder()
        .uri(&url)
        .header("Authorization", &auth_header)
        .header("Host", format!("127.0.0.1:{port}"))
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", client::generate_key())
        .body(())?;

    let websocket_config = WebSocketConfig {
        max_message_size: Some(64 * 1024 * 1024),
        max_frame_size: Some(64 * 1024 * 1024),
        ..Default::default()
    };

    // 禁用证书校验 (LCU 使用自签名证书)
    let tls_connector = TlsConnector::builder()
        .danger_accept_invalid_certs(true)
        .danger_accept_invalid_hostnames(true)
        .build()?;
    let connector = Connector::NativeTls(tls_connector);

    info!(
        "正在连接 LCU WebSocket: wss://127.0.0.1:{}...",
        credentials.port
    );
    let (ws_stream, _) =
        connect_async_tls_with_config(request, Some(websocket_config), false, Some(connector))
            .await?;
    let (mut write, mut read) = ws_stream.split();

    // 订阅所有事件 (Json RPC [5, "OnJsonApiEvent"])
    write
        .send(Message::Text(json!([5, "OnJsonApiEvent"]).to_string()))
        .await?;
    info!("已成功订阅 LCU OnJsonApiEvent");

    let task = tokio::spawn(async move {
        loop {
            let message = tokio::select! {
                _ = shutdown.cancelled() => break,
                message = read.next() => message,
            };
            let Some(message) = message else {
                break;
            };
            match message {
                Ok(Message::Text(text)) => {
                    trace!("WS 原始消息: {}", text);
                    if let Ok(Value::Array(array)) = serde_json::from_str::<Value>(&text) {
                        if array.len() < 3 || array[0] != 8 || array[1] != "OnJsonApiEvent" {
                            continue;
                        }
                        let Some(raw_event) = array[2].as_object() else {
                            continue;
                        };
                        let Some(uri) = raw_event.get("uri").and_then(Value::as_str) else {
                            continue;
                        };
                        let Some(payload) = raw_event.get("data") else {
                            continue;
                        };
                        if let Some(notification) = LcuNotification::parse(uri, payload.clone()) {
                            debug!("WS 广播通知: {uri}");
                            let _ = tx_c.send(notification);
                        }
                    }
                }
                Ok(Message::Close(_)) => {
                    warn!("LCU WebSocket 连接已关闭");
                    break;
                }
                Err(e) => {
                    error!("LCU WebSocket 读取错误: {}", e);
                    break;
                }
                _ => {}
            }
        }
        info!("WebSocket 任务已退出");
    });

    Ok(WsHandle { tx, _task: task })
}
