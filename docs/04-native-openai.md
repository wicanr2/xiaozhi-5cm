# 直連 OpenAI Realtime（C++ 版）

裝置不經 bridge，直接用 TLS WebSocket 連 `wss://api.openai.com/v1/realtime`，上下行音訊都用 G.711 μ-law 8 kHz（`audio/pcmu`）。辨識、對話、合成都由 Realtime 模型一次完成。這是 C++ 版（2026-11-28）的做法，現行的 Rust 版見文末「後續」。Bridge（`server/`）只留作除錯用，container 與映像已刪除，要用時再重建。

## 為什麼這樣做

| 選項 | 結果 |
|---|---|
| WebRTC | 官方嵌入式範例都要 ESP32-S3 加 PSRAM，這顆 C3 沒有 PSRAM |
| WebSocket + PCM 24 kHz | 下行一段語音的 JSON 可能有數十 KB，C3 執行中只剩約 60 KB heap |
| WebSocket + G.711 8 kHz | 單則訊息最大約 4.5 KB（實測），頻寬每秒約 10.7 KB。音質是電話等級 |

韌體沿用 xiaozhi-esp32 v2.5.2 的喚醒詞、螢幕、音訊 codec 和配網，只換掉跟伺服器講話的那一層。

## 協定驗證

`tools/realtime/rt_probe.py` 在主機上模擬裝置：用 OpenAI TTS 產生問句，轉成 8 kHz μ-law，每 20 ms 送一段，靠 server VAD 判斷講完。2026-11-28 以 `gpt-realtime-2.1` 實測：

| 項目 | 結果 |
|---|---|
| 講完到收到第一段語音 | 約 0.4 到 0.6 秒 |
| 工具呼叫 | 模型呼叫 `self_get_device_status`，回填結果後正確回答 Wi-Fi 名稱 |
| 單則訊息最大 | 4,475 bytes |
| 單個 `response.output_audio.delta` 最大 | 4,268 字元（base64），約 3.2 KB 音訊，0.4 秒 |
| 使用者語音轉文字 | 不加提示時輸出簡體；transcription 加 `prompt: 以下是台灣繁體中文的對話。` 後輸出繁體 |

對照 bridge 架構，同一個問題從講完到聽到回答要 5 到 7 秒。

## 韌體結構

| 檔案 | 內容 |
|---|---|
| `firmware/src/main/protocols/openai_realtime_protocol.{h,cc}` | 新的協定類別，實作 xiaozhi 的 `Protocol` 介面 |
| `firmware/src/main/audio/g711.h` | μ-law 編解碼與 16 kHz 轉 8 kHz |
| `firmware/patches/0002-openai-realtime-direct.patch` | AudioService 的 G.711 路徑、Application 改用新協定並跳過 OTA、Wi-Fi 預載清單、熱點前綴改 `XiaoYou` |
| `firmware/instructions.txt` | 給模型的 session 指示，`{MODEL}` 會代入模型名稱 |
| `tools/scripts/gen_xz5cm_config.py` | 由 `device.env` 產生 `main/xz5cm_config.h`（金鑰、模型、Wi-Fi），只存在 `build/` |

### 事件對照

協定類別把 OpenAI 事件翻成 xiaozhi Application 原本就懂的訊息，所以 Application 的狀態機幾乎不用改：

| OpenAI 事件 | 轉成 |
|---|---|
| `response.created` | `{"type":"tts","state":"start"}`，裝置進入說話狀態 |
| `response.output_audio.delta` | 解 base64 後當成 8 kHz 音訊封包送去播放 |
| `response.output_audio_transcript.delta` | 遇到句末標點送一句 `sentence_start` 字幕 |
| `conversation.item.input_audio_transcription.completed` | `{"type":"stt"}`，螢幕顯示使用者說的話 |
| `response.function_call_arguments.done` | 本機 `McpServer` 執行 `tools/call`，結果以 `function_call_output` 回填，再送 `response.create` |
| `response.done` | 依收到的音訊長度估算播放結束時間，結束後 0.4 秒送 `tts stop`，回到聆聽 |

另外有一個本機工具 `end_conversation`：模型判斷主人要結束時呼叫，道別播完就斷線回待命，螢幕切回相框。

### 音訊路徑

| 方向 | 處理 |
|---|---|
| 上行 | 麥克風 16 kHz PCM，每 60 ms 960 點，經 `[1 2 1]/4` 低通後取一半，轉 μ-law，480 bytes 一包 |
| 下行 | μ-law 解回 PCM，用 `esp_ae_rate_cvt` 從 8 kHz 升到 codec 的 24 kHz |
| 本機提示音 | 仍是 OGG Opus，Opus 解碼器保留；8 kHz 封包走 μ-law，其他走 Opus |

直連版不建立 Opus 編碼器，省下的記憶體給 TLS。

## 設定

`device.env`（由 `device.env.example` 複製，不進版控）：

| 變數 | 用途 |
|---|---|
| `OPENAI_API_KEY` | 編進韌體 |
| `OPENAI_REALTIME_MODEL` | 預設 `gpt-realtime-2.1`，可改 `gpt-realtime-2.1-mini` 省錢 |
| `OPENAI_REALTIME_VOICE` | 預設 `marin` |
| `WIFI_1_*` 到 `WIFI_3_*` | 最多三組。開機時補進 NVS，裝置依訊號強度挑一組連 |
| `DEVICE_STA_MAC` | 只供查閱。router 做 MAC 白名單時用這個值 |

上游的 Wi-Fi 元件最多可存 10 組，掃描後依訊號強度排序連線（`esp-wifi-connect` 的 `ssid_manager.cc`、`wifi_station.cc`）。預載只補缺少的 SSID 或更新不同的密碼，已存在且相同的不重寫。

## 金鑰風險

API key 以明文編進韌體。任何人拿到裝置、接上 USB，都能讀出 flash 取得金鑰。加密 flash 需要燒 eFuse，不可逆，本專案不做。建議：

- 為這台機器另開一把 project key，並在 OpenAI 後台設定用量上限。
- 含金鑰的 `build/` 與 `rust/target/` 產物不要散布。

## 費用

依 OpenAI 定價頁，`gpt-realtime-2.1` 推算約為使用者說話每分鐘 0.019 美元、助理說話每分鐘 0.077 美元；mini 版約為三分之一。來源與計算見 [docs/03](03-native-realtime-feasibility.md)。

## 後續

本文記錄 C++ 版的直連做法。之後的工作都在 Rust 版，見 [docs/05](05-rust-plan.md)：

- 實機記憶體量測：docs/05 的「R1 網路與直連」與「記憶體分析與修正」。
- 下行語音：Rust 版把 `response.output_audio.delta` 邊收邊解碼，不用整則放進 RAM，所以下行改用 PCM 24 kHz（`OPENAI_OUTPUT_AUDIO=pcm24`），上行仍是 μ-law 8 kHz。
- 喚醒詞：改為自訓的「你好亮亮」TFLite Micro 模型，見 [docs/06](06-wake-word-plan.md)。
