//! LCU WebSocket 事件循环与订阅分发
//!
//! 架构：
//! - `WsLoop` 持有一个 `tokio::sync::broadcast` channel。
//! - `spawn_ws_loop()` 在后台任务中读取 WebSocket 消息，过滤后广播 `LcuEvent`。

use native_tls::TlsConnector;
use serde::{Deserialize, Serialize};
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LcuEvent {
    pub uri: String,
    #[serde(rename = "data")]
    pub payload: Value,
    #[serde(rename = "eventType")]
    pub event_type: String,
}

pub struct WsHandle {
    pub tx: broadcast::Sender<LcuEvent>,
    _task: JoinHandle<()>,
}

impl WsHandle {
    pub fn subscribe(&self) -> broadcast::Receiver<LcuEvent> {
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
                    if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&text) {
                        if arr.len() >= 3 && arr[0] == 8 && arr[1] == "OnJsonApiEvent" {
                            if let Ok(event) = serde_json::from_value::<LcuEvent>(arr[2].clone()) {
                                // 仅广播我们感兴趣的事件以减少总线压力
                                let uri = &event.uri;
                                if uri.contains("gameflow")
                                    || uri.contains("champ-select")
                                    || uri.contains("ready-check")
                                    || uri.contains("lobby")
                                {
                                    debug!("WS 广播事件: {} ({})", uri, event.event_type);
                                    let _ = tx_c.send(event);
                                }
                            }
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
