# ESP32-C3 直連 OpenAI Realtime 的可行性

> 2026-11-28 的評估紀錄。結論後來在實機驗證，裝置已改為直連，見 [docs/04](04-native-openai.md) 與 [docs/05](05-rust-plan.md)。

現行架構需要筆電上的 bridge。這份文件評估另一條路：裝置不經 bridge，直接用 OpenAI Realtime API 做語音對話。

目前結論：WebRTC 路線在這顆 C3 上不可行；WebSocket 搭配 G.711 8 kHz 是唯一可能的方向，但還沒在實機上量過記憶體，尚未定案。

資料查證日期 2026-11-28。官方頁面的數值是經工具摘要後取得，正式實作前要再對照原頁一次。

## 硬體條件

| 項目 | 值 | 來源 |
|---|---|---|
| 晶片 | ESP32-C3，單核 RISC-V 160 MHz | `esptool flash-id` |
| PSRAM | 沒有 | `esptool` 的 Features 欄只列 Wi-Fi、BT 5、Embedded Flash 4MB |
| 執行中可用 heap | 約 78 KB（出廠 xiaozhi 2.3.0，`free sram: 78280`） | 開機 log 的 `SystemInfo` |

## OpenAI Realtime 的介面

| 項目 | 內容 | 來源 |
|---|---|---|
| WebSocket | `wss://api.openai.com/v1/realtime?model=gpt-realtime-2.1`，標頭 `Authorization: Bearer <key>` | <https://developers.openai.com/api/docs/guides/realtime-websocket> |
| WebRTC | `POST https://api.openai.com/v1/realtime/calls`，送 SDP offer | <https://developers.openai.com/api/docs/guides/realtime-webrtc> |
| WebSocket 音訊格式 | `audio/pcm`（只支援 24 kHz）、`audio/pcmu`（G.711 μ-law）、`audio/pcma`（G.711 A-law）；不支援 Opus | <https://developers.openai.com/api/reference/resources/realtime/client-events> |
| 音訊傳法 | 包在 JSON 事件裡，以 base64 字串傳送 | 同上 |
| 回合判定 | `turn_detection` 可設 `server_vad`、`semantic_vad` 或 `null` | 同上 |
| 函式呼叫 | `session.tools` 宣告，結果用 `function_call_output` 回填 | <https://developers.openai.com/api/docs/guides/realtime-conversations> |
| 短期金鑰 | `POST /v1/realtime/client_secrets`，回傳 `ek_...`，有效期 10 到 7200 秒，預設 600 | <https://developers.openai.com/api/reference/resources/realtime/subresources/client_secrets/methods/create.md> |

官方文件建議瀏覽器與手機用 WebRTC，WebSocket 用在伺服器之間。

## 頻寬估算

下表是依格式推算的數字，不是官方數據：

| 格式 | 原始頻寬 | base64 後 |
|---|---|---|
| PCM16 24 kHz | 48 KB/s | 約 64 KB/s |
| G.711 8 kHz | 8 KB/s | 約 10.7 KB/s |

C3 要同時收送，G.711 的負擔小很多。代價是音質降到電話等級，ES8311 要改用 8 kHz 錄放，或在晶片上重採樣。

## 記憶體估算

| 項目 | 估計用量 | 來源 |
|---|---|---|
| mbedTLS 連線 | 預設約 42 KB；開動態緩衝約 22 KB | Espressif mbedTLS 文件的 heap 表（ESP-IDF v6.1.1，`https_request` 範例）<https://docs.espressif.com/projects/esp-idf/en/stable/esp32c3/api-reference/protocols/mbedtls.html> |
| esp_websocket_client | 收送緩衝各 1 KB，task stack 4 KB | `esp_websocket_client.c` 預設值 <https://github.com/espressif/esp-protocols/blob/master/components/esp_websocket_client/esp_websocket_client.c> |
| JSON 與 base64 處理 | 未估 | 伺服器的 `response.output_audio.delta` 要邊收邊解，不能整包緩衝 |

TLS 加 WebSocket 估計要 28 到 48 KB，放進 78 KB 還有空間。但現行 xiaozhi 韌體同時跑 LVGL、喚醒詞和 Opus，這些記憶體在直連版要讓出來，所以實際上是另寫一套韌體。

## 現成實作

| 專案 | 晶片 | 是否需要 PSRAM | 傳輸 | 來源 |
|---|---|---|---|---|
| openai/openai-realtime-embedded（`esp32` 分支） | ESP32-S3 | 需要（octal PSRAM） | WebRTC | <https://github.com/openai/openai-realtime-embedded> |
| espressif/esp-webrtc-solution `openai_demo` | ESP32-S3-Korvo-2 | 需要 | WebRTC + Opus | <https://github.com/espressif/esp-webrtc-solution/tree/main/solutions/openai_demo> |
| KALO-ESP32-Voice-Chat-AI-Friends | ESP32、ESP32-S3（Arduino） | 自述 Realtime 模式不需要 | WebSocket 直連，API key 寫在韌體 | <https://github.com/kaloprojects/KALO-ESP32-Voice-Chat-AI-Friends> |

查不到在 ESP32-C3 上直連 OpenAI Realtime 的專案，也查不到直連 OpenAI 的 xiaozhi-esp32 分支。

## 金鑰放哪裡

| 做法 | 風險 |
|---|---|
| 正式 API key 編進韌體 | 任何人接上 USB 就能讀出 flash 取得金鑰。加密 flash 要燒 eFuse，不可逆，本專案規則禁止 |
| 裝置向小服務換短期金鑰 `ek_...` | 需要一個常駐的 HTTPS 服務，但它只發金鑰、不轉送音訊，負載很小 |

第二種做法仍需要一台常駐主機，但不必是現在的 bridge。

## 費用

`gpt-realtime-2.1` 每百萬 token：音訊輸入 32 美元、音訊輸出 64 美元；mini 版分別是 10 與 20 美元。使用者音訊每 100 ms 算 1 token，助理音訊每 50 ms 算 1 token。來源：<https://developers.openai.com/api/docs/pricing>、<https://developers.openai.com/api/docs/guides/realtime-costs>。

依此推算，`gpt-realtime-2.1` 約為使用者說話每分鐘 0.019 美元、助理說話每分鐘 0.077 美元。每一輪都會重送整段對話，所以 session 越長單輪越貴。

## 下一步

1. 在 C3 上寫一支最小的測試韌體：連 Wi-Fi，用 TLS WebSocket 連 Realtime，送一段 G.711 音訊，收回語音，記錄過程中的最低 free heap。
2. 依量測結果決定要不要另寫直連韌體。量不出足夠餘裕就維持 bridge 架構，把 bridge 搬到常開主機。
