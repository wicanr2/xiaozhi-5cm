//! OpenAI Realtime API 客戶端：TLS WebSocket，上行 G.711 μ-law 8 kHz，下行 PCM 24 kHz 或 μ-law（OPENAI_OUTPUT_AUDIO）。
//!
//! WebSocket 回呼在 esp_websocket_client 的 task 裡執行，而且執行期間持有 client 的鎖。
//! 事件分兩條 channel：
//! - 控制事件走無上限 channel，回呼不會因它卡住，所以不會擋住其他執行緒送訊息。
//! - 語音走有上限 channel，滿時回呼等待，TCP 視窗跟著填滿，伺服器自然放慢。
//!   消化語音的必須是不會呼叫 send 的播放執行緒，否則會跟鎖互等。

use std::{
    borrow::Cow,
    sync::{
        mpsc::{channel, Receiver, Sender},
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

// 注意：serde 只有在欄位型別「直接」是 Cow<str> 時才借用輸入緩衝（不複製）；
// 寫成 Option<Cow<str>> 會一律複製成新字串。缺欄位時 default 為空字串。
#[derive(Deserialize)]
struct RawEvent<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow, default)]
    delta: Cow<'a, str>,
    #[serde(borrow, default)]
    transcript: Cow<'a, str>,
    #[serde(borrow, default)]
    name: Cow<'a, str>,
    #[serde(borrow, default)]
    call_id: Cow<'a, str>,
    #[serde(borrow, default)]
    arguments: Cow<'a, str>,
    #[serde(borrow, default)]
    response: Option<RawResponse<'a>>,
    #[serde(borrow, default)]
    error: Option<RawError<'a>>,
}

#[derive(Deserialize)]
struct RawResponse<'a> {
    #[serde(borrow, default)]
    status: Cow<'a, str>,
}

#[derive(Deserialize)]
struct RawError<'a> {
    #[serde(borrow, default)]
    code: Cow<'a, str>,
    #[serde(borrow, default)]
    message: Cow<'a, str>,
}

fn s(v: Cow<'_, str>) -> String {
    v.into_owned()
}

fn to_event(raw: RawEvent<'_>) -> Option<Event> {
    Some(match raw.kind.as_ref() {
        "response.output_audio_transcript.delta" => Event::TranscriptDelta(s(raw.delta)),
        "response.created" => Event::ResponseCreated,
        "response.done" => Event::ResponseDone { status: raw.response.map(|r| s(r.status)).unwrap_or_default() },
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

/// 語音緩衝格數，每格 60 ms（PCM 24 kHz 為 2,880 bytes），共約 0.24 秒；
/// gpt-audio 清唱時生產端比播放快，佇列會一直是滿的，每多一格就多佔 2.9 KB；
/// 滿了就靠 TCP 流量控制，格數多只會多吃記憶體
const AUDIO_SLOTS: usize = 4;
/// base64 一次解 3,840 字元 = 2,880 bytes = 60 ms 的 24 kHz 16-bit PCM
const B64_BLOCK: usize = 3840;
/// 非語音訊息的重組緩衝初始容量（session.updated、response.done 等，通常數 KB）；
/// 語音訊息不經過這裡，邊收邊解碼
const ASSEMBLE_CAP: usize = 8 * 1024;
/// 偶爾有大訊息把緩衝撐大後，超過這個容量就縮回去
const ASSEMBLE_KEEP: usize = 16 * 1024;
const AUDIO_TYPE: &[u8] = br#""type":"response.output_audio.delta""#;
const DELTA_KEY: &[u8] = br#""delta":""#;
/// 在訊息開頭這麼多 bytes 內找語音標記
const SNIFF_LEN: usize = 4096;

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// 語音訊息的串流解碼：從 "delta":" 之後開始收 base64，每滿 3,840 字元（60 ms）解碼送出，
/// 遇到結尾的引號就停。整則訊息（PCM 一則可達 25 KB）不必先放進記憶體。
/// gpt-audio（voice.rs）也用它：`pcm24` 為 true 時一律當 24 kHz PCM，不看 OUTPUT_PCM24 設定。
pub(crate) struct AudioStream {
    b64: Vec<u8>,
    ended: bool,
    pcm24: bool,
}

impl AudioStream {
    pub(crate) fn new(pcm24: bool) -> Self {
        Self { b64: Vec::with_capacity(B64_BLOCK), ended: false, pcm24 }
    }

    /// 收 base64；遇到結尾引號就送出剩下的並停止，回傳用掉的 bytes 數（含引號）
    pub(crate) fn feed(&mut self, data: &[u8], audio_tx: &AudioTx) -> Option<usize> {
        if self.ended {
            return None;
        }
        for (i, &c) in data.iter().enumerate() {
            match c {
                b'"' => {
                    self.flush(audio_tx);
                    self.ended = true;
                    return Some(i + 1);
                }
                // JSON 可能把 / 寫成 \/
                b'\\' => {}
                _ => {
                    self.b64.push(c);
                    if self.b64.len() == B64_BLOCK {
                        self.flush(audio_tx);
                    }
                }
            }
        }
        None
    }

    pub(crate) fn finish(&mut self, audio_tx: &AudioTx) {
        if !self.ended {
            self.flush(audio_tx);
        }
        self.ended = false;
    }

    fn flush(&mut self, audio_tx: &AudioTx) {
        if self.b64.is_empty() {
            return;
        }
        let mut bytes = [0u8; B64_BLOCK / 4 * 3];
        match B64.decode_slice(&self.b64, &mut bytes) {
            // 語音緩衝滿時 send 會等待，形成流量控制
            Ok(n) => {
                send_audio(audio_tx, to_chunk(&bytes[..n], self.pcm24));
            }
            Err(e) => error!("語音 base64 解碼失敗：{e}"),
        }
        self.b64.clear();
    }
}

fn to_chunk(bytes: &[u8], force_pcm24: bool) -> AudioChunk {
    if force_pcm24 || crate::config::OUTPUT_PCM24 {
        AudioChunk::Pcm24(bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect())
    } else {
        AudioChunk::Ulaw(bytes.to_vec())
    }
}

/// WebSocket 回呼的收訊狀態
struct RxState {
    assembling: Vec<u8>,
    audio: AudioStream,
    in_audio: bool,
}

/// 下行語音佇列的送出端與接收端（audioq.rs，不用 std mpsc 的原因見該檔）
pub type AudioTx = crate::audioq::Tx<AudioChunk>;
pub type AudioRx = crate::audioq::Rx<AudioChunk>;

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
    pub audio: Option<AudioRx>,
    /// 同一條語音佇列的送出端：gpt-audio 清唱接在對話語音後面播放（播放執行緒對話中只讀這一條）
    pub audio_tx: AudioTx,
}

impl Realtime {
    pub fn connect(api_key: &str, model: &str) -> Result<Self> {
        let (tx, rx) = channel::<Event>();
        let (audio_tx, audio_rx) = crate::audioq::bounded::<AudioChunk>(AUDIO_SLOTS);
        let url = format!("wss://api.openai.com/v1/realtime?model={model}");
        let headers = format!("Authorization: Bearer {api_key}\r\n");
        let config = EspWebSocketClientConfig {
            headers: Some(&headers),
            // 超過緩衝的訊息會分段送來，由下方重組；收送緩衝各配置一份，越小越省記憶體
            buffer_size: 2048,
            task_stack: 8192,
            crt_bundle_attach: Some(sys::esp_crt_bundle_attach),
            network_timeout_ms: Duration::from_secs(10),
            ..Default::default()
        };

        let mut rx_state = RxState { assembling: Vec::with_capacity(ASSEMBLE_CAP), audio: AudioStream::new(false), in_audio: false };
        let audio_tx_out = audio_tx.clone();
        let client = EspWebSocketClient::new(&url, &config, Duration::from_secs(15), move |ev| {
            handle_ws_event(ev, &mut rx_state, &tx, &audio_tx);
        })
        .map_err(|e| anyhow!("WebSocket 建立失敗：{e:?}"))?;
        Ok(Self {
            sender: RtSender { client: Arc::new(Mutex::new(client)) },
            events: rx,
            audio: Some(audio_rx),
            audio_tx: audio_tx_out,
        })
    }
}

/// 在 WebSocket task 裡送出語音；channel 滿了就等播放執行緒消化（流量控制）。
///
/// 不用會阻塞的 `send`：阻塞時 std 會替這條 C 建立的 task 建立 `Thread` 物件，
/// task 在連線關閉時刪除，這份物件（約 270 bytes）不會釋放，每次對話累積一次。
/// `try_send` 加 sleep 只用到 FreeRTOS 的 vTaskDelay。
pub(crate) fn send_audio(audio_tx: &AudioTx, mut chunk: AudioChunk) {
    loop {
        match audio_tx.try_send(chunk) {
            Ok(()) => return,
            Err(crate::audioq::TrySendError::Full(c)) => {
                chunk = c;
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(crate::audioq::TrySendError::Disconnected) => return,
        }
    }
}

fn handle_ws_event(
    ev: &Result<esp_idf_svc::ws::client::WebSocketEvent<'_>, esp_idf_svc::io::EspIOError>,
    st: &mut RxState,
    tx: &Sender<Event>,
    audio_tx: &AudioTx,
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
            // SAFETY: 查詢目前 task（esp_websocket）的 stack 剩餘最小值（bytes）
            log::info!("[stack] WebSocket task 剩餘最少 {} bytes", unsafe { sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut()) });
            let _ = tx.send(Event::Disconnected);
        }
        WebSocketEventType::Text(msg) => {
            let data = msg.data();
            if msg.is_first() {
                st.assembling.clear();
                st.in_audio = false;
            }
            if st.in_audio {
                st.audio.feed(data, audio_tx);
                if msg.is_last() {
                    st.audio.finish(audio_tx);
                    st.in_audio = false;
                }
                return;
            }
            st.assembling.extend_from_slice(data);
            // 語音訊息：一看到 type 與 "delta":" 就改成串流解碼。第一段有時很短（不到 200 bytes），
            // 標記還沒到，所以前 4 KB 內每收一段都再找一次
            if st.assembling.len() <= SNIFF_LEN && find(&st.assembling, AUDIO_TYPE).is_some() {
                if let Some(p) = find(&st.assembling, DELTA_KEY) {
                    let buf = std::mem::take(&mut st.assembling);
                    st.in_audio = true;
                    st.audio.feed(&buf[p + DELTA_KEY.len()..], audio_tx);
                    st.assembling = buf;
                    st.assembling.clear();
                    if msg.is_last() {
                        st.audio.finish(audio_tx);
                        st.in_audio = false;
                    }
                    return;
                }
            }
            if !msg.is_last() {
                return;
            }
            if st.assembling.len() > ASSEMBLE_CAP {
                let head = &st.assembling[..st.assembling.len().min(60)];
                info!("大訊息 {} bytes：{}", st.assembling.len(), String::from_utf8_lossy(head));
            }
            match serde_json::from_slice::<RawEvent>(&st.assembling) {
                // 備援：type 或 delta 不在第一段時，整則解析（delta 借用緩衝，不複製）
                Ok(raw) if raw.kind == "response.output_audio.delta" => {
                    for part in raw.delta.as_bytes().chunks(B64_BLOCK) {
                        let mut bytes = [0u8; B64_BLOCK / 4 * 3];
                        if let Ok(n) = B64.decode_slice(part, &mut bytes) {
                            send_audio(audio_tx, to_chunk(&bytes[..n], false));
                        }
                    }
                }
                Ok(raw) => {
                    if let Some(event) = to_event(raw) {
                        let _ = tx.send(event);
                    }
                }
                Err(e) => error!("JSON 解析失敗（{} bytes）：{e}", st.assembling.len()),
            }
            st.assembling.clear();
            if st.assembling.capacity() > ASSEMBLE_KEEP {
                st.assembling.shrink_to(ASSEMBLE_CAP);
            }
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
                    "transcription": {"model": crate::config::TRANSCRIBE_MODEL, "language": "zh",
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
