//! OpenAI Realtime API 客戶端：TLS WebSocket、G.711 μ-law 8 kHz。
//!
//! WebSocket 回呼在 esp_websocket_client 的 task 裡執行，而且執行期間持有 client 的鎖。
//! 事件分兩條 channel：
//! - 控制事件走無上限 channel，回呼不會因它卡住，所以不會擋住其他執行緒送訊息。
//! - 語音走有上限 channel，滿時回呼等待，TCP 視窗跟著填滿，伺服器自然放慢。
//!   消化語音的必須是不會呼叫 send 的播放執行緒，否則會跟鎖互等。

use std::{
    borrow::Cow,
    sync::{
        mpsc::{channel, sync_channel, Receiver, Sender, SyncSender},
        Arc, Mutex,
    },
    time::Duration,
};

use anyhow::{anyhow, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use esp_idf_svc::{
    sys,
    ws::{
        client::{EspWebSocketClient, EspWebSocketClientConfig, WebSocketEventType},
        FrameType,
    },
};
use log::{error, info};
use serde::Deserialize;

/// 送給主程式的事件（已脫離 WebSocket 緩衝區）
#[derive(Debug)]
pub enum Event {
    Connected,
    Disconnected,
    SessionUpdated,
    SpeechStarted,
    SpeechStopped,
    UserTranscript(String),
    ResponseCreated,
    TranscriptDelta(String),
    FunctionCall { name: String, call_id: String, arguments: String },
    ResponseDone { status: String },
    Error { code: String, message: String },
}

#[derive(Deserialize)]
struct RawEvent<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow, default)]
    delta: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    transcript: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    name: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    call_id: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    arguments: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    response: Option<RawResponse<'a>>,
    #[serde(borrow, default)]
    error: Option<RawError<'a>>,
}

#[derive(Deserialize)]
struct RawResponse<'a> {
    #[serde(borrow, default)]
    status: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct RawError<'a> {
    #[serde(borrow, default)]
    code: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    message: Option<Cow<'a, str>>,
}

fn s(v: Option<Cow<'_, str>>) -> String {
    v.map(|c| c.into_owned()).unwrap_or_default()
}

fn to_event(raw: RawEvent<'_>) -> Option<Event> {
    Some(match raw.kind.as_ref() {
        "response.output_audio_transcript.delta" => Event::TranscriptDelta(s(raw.delta)),
        "response.created" => Event::ResponseCreated,
        "response.done" => Event::ResponseDone { status: s(raw.response.and_then(|r| r.status)) },
        "response.function_call_arguments.done" => Event::FunctionCall {
            name: s(raw.name),
            call_id: s(raw.call_id),
            arguments: s(raw.arguments),
        },
        "conversation.item.input_audio_transcription.completed" => Event::UserTranscript(s(raw.transcript)),
        "input_audio_buffer.speech_started" => Event::SpeechStarted,
        "input_audio_buffer.speech_stopped" => Event::SpeechStopped,
        "session.updated" => Event::SessionUpdated,
        "error" => {
            let e = raw.error?;
            Event::Error { code: s(e.code), message: s(e.message) }
        }
        _ => return None,
    })
}

/// 語音緩衝格數，每格 60 ms（PCM 24 kHz 為 2,880 bytes），共約 0.96 秒
const AUDIO_SLOTS: usize = 16;
/// base64 一次解 3,840 字元 = 2,880 bytes = 60 ms 的 24 kHz 16-bit PCM
const B64_BLOCK: usize = 3840;
/// 重組緩衝：PCM 24 kHz 單則訊息實測最大約 25.8 KB，一開機就配置、重複使用
const ASSEMBLE_CAP: usize = 28 * 1024;

/// 播放執行緒收到的語音
pub enum AudioChunk {
    /// 24 kHz 16-bit 單聲道 PCM，可直接寫進 codec
    Pcm24(Vec<i16>),
    /// G.711 μ-law 8 kHz
    Ulaw(Vec<u8>),
}

/// 可在多條執行緒共用的送出端（麥克風執行緒與控制執行緒都會送）
#[derive(Clone)]
pub struct RtSender {
    client: Arc<Mutex<EspWebSocketClient<'static>>>,
}

impl RtSender {
    pub fn send_json(&self, value: &serde_json::Value) -> Result<()> {
        let text = serde_json::to_string(value)?;
        self.send_text(&text)
    }

    pub fn send_text(&self, text: &str) -> Result<()> {
        let mut c = self.client.lock().map_err(|_| anyhow!("ws lock poisoned"))?;
        c.send(FrameType::Text(false), text.as_bytes())?;
        Ok(())
    }

    /// 送一段 μ-law 8 kHz 音訊
    pub fn send_audio(&self, ulaw: &[u8]) -> Result<()> {
        let mut msg = String::with_capacity(48 + ulaw.len() * 4 / 3);
        msg.push_str(r#"{"type":"input_audio_buffer.append","audio":""#);
        B64.encode_string(ulaw, &mut msg);
        msg.push_str(r#""}"#);
        self.send_text(&msg)
    }

    pub fn is_connected(&self) -> bool {
        self.client.lock().map(|c| c.is_connected()).unwrap_or(false)
    }
}

pub struct Realtime {
    pub sender: RtSender,
    pub events: Receiver<Event>,
    /// μ-law 8 kHz 語音，交給播放執行緒
    pub audio: Option<Receiver<AudioChunk>>,
}

impl Realtime {
    pub fn connect(api_key: &str, model: &str) -> Result<Self> {
        let (tx, rx) = channel::<Event>();
        let (audio_tx, audio_rx) = sync_channel::<AudioChunk>(AUDIO_SLOTS);
        let url = format!("wss://api.openai.com/v1/realtime?model={model}");
        let headers = format!("Authorization: Bearer {api_key}\r\n");
        let config = EspWebSocketClientConfig {
            headers: Some(&headers),
            // 單則訊息最大約 4.5 KB；超過緩衝會分段送來，由下方重組
            buffer_size: 4096,
            task_stack: 8192,
            crt_bundle_attach: Some(sys::esp_crt_bundle_attach),
            network_timeout_ms: Duration::from_secs(10),
            ..Default::default()
        };

        let mut assembling: Vec<u8> = Vec::with_capacity(ASSEMBLE_CAP);
        let client = EspWebSocketClient::new(&url, &config, Duration::from_secs(15), move |ev| {
            handle_ws_event(ev, &mut assembling, &tx, &audio_tx);
        })
        .map_err(|e| anyhow!("WebSocket 建立失敗：{e:?}"))?;
        Ok(Self {
            sender: RtSender { client: Arc::new(Mutex::new(client)) },
            events: rx,
            audio: Some(audio_rx),
        })
    }
}

fn handle_ws_event(
    ev: &Result<esp_idf_svc::ws::client::WebSocketEvent<'_>, esp_idf_svc::io::EspIOError>,
    assembling: &mut Vec<u8>,
    tx: &Sender<Event>,
    audio_tx: &SyncSender<AudioChunk>,
) {
    let ev = match ev {
        Ok(ev) => ev,
        Err(e) => {
            // esp_websocket_client 1.8 新增的事件（如 BEGIN、HEADER_RECEIVED）esp-idf-svc 不認得，會回 INVALID_ARG
            log::debug!("WebSocket 事件略過：{e:?}");
            return;
        }
    };
    match &ev.event_type {
        WebSocketEventType::Connected => {
            let _ = tx.send(Event::Connected);
        }
        WebSocketEventType::Disconnected | WebSocketEventType::Closed => {
            let _ = tx.send(Event::Disconnected);
        }
        WebSocketEventType::Text(msg) => {
            if msg.is_first() {
                assembling.clear();
            }
            assembling.extend_from_slice(msg.data());
            if !msg.is_last() {
                return;
            }
            match serde_json::from_slice::<RawEvent>(assembling) {
                Ok(raw) if raw.kind == "response.output_audio.delta" => {
                    if let Some(delta) = raw.delta {
                        // 分塊解碼，不一次配置整段（PCM 一個 delta 約 19 KB）；
                        // 語音緩衝滿時 send 會等待，形成流量控制
                        for part in delta.as_bytes().chunks(B64_BLOCK) {
                            let mut bytes = vec![0u8; part.len() / 4 * 3];
                            let Ok(n) = B64.decode_slice(part, &mut bytes) else { break };
                            bytes.truncate(n);
                            let chunk = if crate::config::OUTPUT_PCM24 {
                                AudioChunk::Pcm24(
                                    bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect(),
                                )
                            } else {
                                AudioChunk::Ulaw(bytes)
                            };
                            let _ = audio_tx.send(chunk);
                        }
                    }
                }
                Ok(raw) => {
                    if let Some(event) = to_event(raw) {
                        let _ = tx.send(event);
                    }
                }
                Err(e) => error!("JSON 解析失敗（{} bytes）：{e}", assembling.len()),
            }
            // 保留容量重複使用，避免反覆配置造成碎片化
            assembling.clear();
        }
        _ => {}
    }
}

/// session.update：G.711 μ-law 上下行、server VAD、繁體轉錄提示
pub fn session_update(instructions: &str, voice: &str, tools: serde_json::Value) -> serde_json::Value {
    let output_format = if crate::config::OUTPUT_PCM24 {
        serde_json::json!({"type": "audio/pcm", "rate": 24000})
    } else {
        serde_json::json!({"type": "audio/pcmu"})
    };
    serde_json::json!({
        "type": "session.update",
        "session": {
            "type": "realtime",
            "instructions": instructions,
            "audio": {
                "input": {
                    "format": {"type": "audio/pcmu"},
                    "transcription": {"model": "gpt-4o-mini-transcribe", "language": "zh",
                                      "prompt": "以下是台灣繁體中文的對話。"},
                    "turn_detection": {"type": "server_vad", "silence_duration_ms": 500}
                },
                "output": {"format": output_format, "voice": voice}
            },
            "tools": tools,
            "tool_choice": "auto"
        }
    })
}

pub fn log_heap(tag: &str) {
    // SAFETY: 純查詢函式
    let (free, min, largest) = unsafe {
        (
            sys::esp_get_free_heap_size(),
            sys::esp_get_minimum_free_heap_size(),
            sys::heap_caps_get_largest_free_block(sys::MALLOC_CAP_8BIT),
        )
    };
    info!("[heap] {tag}: free {free} min {min} largest {largest}");
}
