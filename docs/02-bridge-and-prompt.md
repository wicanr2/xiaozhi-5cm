# Bridge 設定、修改與 prompt 機制

> 裝置改為直連 OpenAI 之前的架構紀錄。bridge 現在只當除錯用，`xz5cm-server` container 與映像已刪除；要用時以 `docker compose -f server/docker-compose.yml up -d --build` 重建（會重新下載約 10.8 GB 的上游映像）。

Bridge 是 [xinnan-tech/xiaozhi-esp32-server](https://github.com/xinnan-tech/xiaozhi-esp32-server) `v0.9.8` 的官方映像 `ghcr.io/xinnan-tech/xiaozhi-esp32-server:server_0.9.8`。本 repo 在官方映像上加裝 OpenCC，建成本地映像 `xz5cm-server:0.9.8-zhtw`（`server/Dockerfile`）。其餘行為的改變都靠設定檔和掛載檔。以下行號都指上游 v0.9.8 的 `main/xiaozhi-server/`。

## 一輪對話怎麼走

1. 裝置開機後打 OTA 介面 `http://<主機>:8003/xiaozhi/ota/`，拿到 WebSocket 位址 `ws://<主機>:8000/xiaozhi/v1/`。
2. 裝置在本機偵測喚醒詞「你好小智」，接著連 WebSocket，送 `hello`，之後持續送 16 kHz、60 ms 一幀的 Opus 音訊。
3. Bridge 用 SileroVAD 判斷講完沒有。靜音 200 ms 就切段。
4. 整段音訊存成 wav，送 OpenAI `gpt-4o-mini-transcribe` 轉文字（`OpenaiASR`）。
5. 文字加上 system prompt 和對話歷史，連同工具清單送給 LLM。
6. LLM 回覆時，可能直接給文字，也可能呼叫工具。工具結果回填後再問一次 LLM。
7. 回覆文字逐句交給 Edge TTS（`zh-TW-HsiaoChenNeural`），再轉成 Opus 串流回裝置播放。螢幕同步顯示文字。

## 設定檔的產生方式

```
server/.env ──┐
              ├─ render-config.sh (envsubst) ─▶ server/data/.config.yaml
server/config.template.yaml ┘                         │
                                                      ▼
                              上游 config.yaml  ◀── 遞迴合併（.config.yaml 優先）
```

上游在 `config/config_loader.py:36` 讀 `data/.config.yaml`，再用 `merge_configs` 遞迴蓋過內建的 `config.yaml`。所以 `config.template.yaml` 只寫要改的欄位，其他沿用上游預設。`.config.yaml` 含 API key，權限 600，不進版控。

## System prompt 的組成

送給 LLM 的 system prompt 分三層，由外到內：

| 層 | 來源 | 可否修改 |
|---|---|---|
| 外框 | 上游 `agent-base-prompt.txt`（設定鍵 `prompt_template`） | 本 repo 未改 |
| 身分 | 設定鍵 `prompt`，也就是 `config.template.yaml` 的 `prompt:` | 本 repo 主要改這裡 |
| 即時資訊 | 時間、日期、農曆、位置、天氣 | 程式自動填 |

外框是一份 Jinja2 範本，由 `core/utils/prompt_manager.py:249` 的 `build_enhanced_prompt` 渲染。重要的變數：

| 變數 | 填入內容 |
|---|---|
| `{{base_prompt}}` | 設定鍵 `prompt` 的全文，放在 `<identity>` 區塊 |
| `{{language}}` | 目前選用 TTS 的 `language` 欄位，沒填時是「中文」（`prompt_manager.py:278`）。本 repo 填「繁體中文（台灣用語）」 |
| `{{current_time}}` | 每一輪都換成當下的 `HH:MM`（`core/utils/dialogue.py:111`） |
| `{{local_address}}`、`{{weather_info}}` | 依裝置 IP 查城市與天氣。裝置在區網內，IP 是私有位址，查不到城市 |
| `emoji_enabled` | 裝置 `hello` 沒宣告 `emoji` 時預設為真，回覆開頭可帶一個表情，bridge 會抽出來給螢幕顯示 |

外框裡已有的規則：

- 回覆要短、口語化、不用 Markdown。
- 回覆一律使用 `{{language}}`。
- 容忍 ASR 錯字，看懂意思直接回答。
- 道別時要呼叫 `handle_exit_intent`。
- 只有請求明確對應某個工具時才呼叫。

最後一條會讓模型傾向不呼叫工具，所以身分層要明寫「問到 Wi-Fi、音量、電量時一定先呼叫 `self_get_device_status`」。

外框還有一段 `<safety_compliance>`，內容是上游作者寫的政治立場聲明。本 repo 沒有覆寫外框，這段仍會送出。要移除得自備一份範本，並把 `prompt_template` 指過去。

### 身分層的內容

`config.template.yaml` 的 `prompt:` 寫了四類資訊：

| 段落 | 用意 |
|---|---|
| 關於你自己 | 模型名稱由 `render-config.sh` 依 `LLM` 與 `OPENAI_MODEL` 代入 `${MODEL_DESC}`。沒寫的話，模型會回「我是桌上型小助理」這類空話 |
| 硬體 | 讓模型能回答「你是什麼裝置」 |
| 裝置狀態 | 指定 Wi-Fi、音量、電量問題要先呼叫工具 |
| 回答方式 | 繁體中文、台灣用語、一到三句；不知道才說不知道 |

改 prompt 的步驟：編輯 `config.template.yaml`，執行 `server/render-config.sh`，再執行 `docker compose -f server/docker-compose.yml restart`。

## 工具

每一輪 LLM 都會收到工具清單，啟動 log 的「当前支持的函数列表」會列出來：

| 來源 | 工具 |
|---|---|
| bridge 外掛 | `get_news_from_newsnow`、`get_lunar`、`handle_exit_intent`、`change_role`、`web_search`、`play_music`、`get_weather` |
| 裝置 MCP（韌體註冊） | `self_get_device_status`、`self_audio_speaker_set_volume`、`self_screen_set_theme`、`self_set_press_to_talk` |
| 虛擬工具 | `direct_answer`（`core/connection.py:60`），模型可把回覆寫在參數裡，bridge 邊收邊送 TTS |

`self_get_device_status` 會回傳 `network.ssid` 與訊號強度（韌體 `main/boards/common/wifi_board.cc:336`），所以 Wi-Fi 問題答得出來。

## LLM 選項與限制

| `LLM=` | 端點 | 適用 |
|---|---|---|
| `ChatGPTResponsesLLM` | `/v1/responses` | 推理模型，可設 `OPENAI_REASONING_EFFORT`。目前用 `gpt-6.2-sol` + `high` |
| `ChatGPTLLM` | `/v1/chat/completions` | 非推理模型或不需調推理深度的模型，例如 `gpt-4o-mini`、`gpt-4.1`、`gpt-5.5` |
| `DeepSeekLLM` | `https://api.deepseek.com` | 需要 `DEEPSEEK_API_KEY`，本專案尚未驗證 |

2026-11-28 對 `/v1/chat/completions` 實測（帶一個工具）：

| 模型 | 不帶 effort | 帶 effort |
|---|---|---|
| gpt-4o-mini、gpt-4.1 | 可用 | 不適用 |
| gpt-5.5 | 可用 | 400：`Function tools with reasoning_effort are not supported` |
| gpt-6-sol、gpt-6.2-sol、gpt-6.2-astra | 400，同上 | 400，同上；`none` 也不接受 |

錯誤訊息建議改用 `/v1/responses`，所以新增了 `ChatGPTResponsesLLM`。

延遲實測（從送出到收完，單位秒）：

| 情境 | gpt-4o-mini | gpt-5.5 | gpt-6.2-sol high |
|---|---|---|---|
| 簡答「天空為什麼是藍的」，無工具 | 1.9 | | 1.9 |
| 算術題，帶工具 | | 1.4 | 6.7 |
| 問 Wi-Fi，第一輪呼叫工具 | 0.9 | 1.4 | 2.5 |

推理深度 high 遇到需要思考的題目會先想完才出字，裝置會安靜好幾秒。嫌慢就把 `OPENAI_REASONING_EFFORT` 改成 `low` 或 `medium`。

## 對上游的修改

| 檔案 | 掛載到容器 | 內容 |
|---|---|---|
| `server/patches/openai_responses.py` | `core/providers/llm/openai_responses/openai_responses.py` | 新增的 provider。把 chat 格式的對話與工具轉成 Responses API 格式，再把串流事件轉回 `connection.py` 預期的 `(content, tool_calls)` |
| `server/patches/helloHandle.py` | `core/handle/helloHandle.py` | 喚醒回覆句改繁體中文。上游寫死在 `WAKEUP_CONFIG["responses"]`（第 20 行），設定檔改不到。差異見 `helloHandle.py.diff` |
| `server/patches/zhtw.py` | `core/utils/zhtw.py` | 新增的轉換模組 `to_tw()`，用 OpenCC `s2twp` 把簡體轉成台灣繁體。規則見下一節 |
| `server/patches/sendAudioHandle.py` | `core/handle/sendAudioHandle.py` | 送往裝置的字幕先過 `to_tw()`：`send_tts_message` 的 `text`（第 284 行）、`send_stt_message` 的 `stt_text`（第 320 行）、`send_display_message`（第 351 行）。差異見 `sendAudioHandle.py.diff` |
| `server/patches/tts_base.py` | `core/providers/tts/base.py` | 送進 TTS 的文字先過 `to_tw()`：`to_tts_stream`（第 125 行）和 `to_tts`（第 195 行）。語音與字幕用同一份轉好的文字。差異見 `tts_base.py.diff` |
| `server/config.template.yaml` | 經 render 成 `data/.config.yaml` | prompt、TTS `language`、`end_prompt`、`system_error_response` 改繁中；`exit_commands`、`wakeup_words` 補繁體寫法；新增 `ChatGPTResponsesLLM` |
| `server/Dockerfile` | 建成 `xz5cm-server:0.9.8-zhtw` | 安裝 `opencc==1.4.2`（`requirements-zhtw.txt` 鎖 hash），並產生簡體字表 `/opt/xz5cm/simplified_chars.txt` |

喚醒回覆的流程：喚醒後先播快取的語音檔（`data/.wakeup_words.yaml` 記錄對應文字）。距上次產生超過 10 秒，就從 `WAKEUP_CONFIG["responses"]` 隨機挑一句重新合成，供下次使用。換句子後要刪掉舊快取，否則第一次仍會播舊的簡體句。

### 簡繁轉換

裝置螢幕顯示的文字只有三種來源：`tts` 訊息的 `sentence_start`、`stt` 訊息，以及工具呼叫時的 `send_display_message`（也是 `stt`）。這三處都在 `sendAudioHandle.py`。語音則一律經過 TTS 基底類別的 `to_tts_stream` 或 `to_tts`。上游寫死的句子都走這兩條路，例如 `system_error_response`、`handle_exit_intent` 的「再见，祝您生活愉快！」、工具出錯時的「哎呀，网络遇到点问题」、`play_music` 的播放提示。所以只改這兩個檔就能涵蓋全部出口，不必逐一改外掛。

`to_tw()` 的規則：

| 情況 | 處理 |
|---|---|
| 文字裡沒有簡體專用字 | 原樣送出。LLM 依 prompt 多半已輸出繁體，`s2twp` 對繁體也會套 IT 詞彙，例如「打開」改成「開啟」、「類型」改成「型別」，所以不轉 |
| 有簡體專用字 | 整段用 `s2twp` 轉換，例如「这个软件的信息」轉成「這個軟體的資訊」 |
| 「类型、打开、支持、对象、菜单、窗口」 | 只轉字形，不換成「型別、開啟、支援、物件、選單、視窗」 |
| 缺套件或轉換失敗 | 原文照送，記一筆 log |

簡體專用字表在建置映像時產生。做法是用 OpenCC 附的 `opencc_dict` 匯出 `STCharacters`，挑出繁體候選不含自己的字，例如「这 → 這」列入，「台 → 臺 檯 颱 台」不列入。OpenCC 1.4.2 產出 3,809 字。

### 升級上游時要重看的地方

- `helloHandle.py`、`sendAudioHandle.py`、`tts_base.py` 三份 `.diff`，確認上游對應的函式沒改。
- `connection.py` 的 `_merge_tool_calls` 介面。
- 上游新增的外掛或訊息類型，是否繞過 `sendAudioHandle.py` 直接 `websocket.send` 文字。

## 已知限制

- ASR 等整段錄完才上傳，沒有串流辨識。講完到出字約 2 秒。
- 螢幕字型 `font_noto_sans_common_14_1` 收 6,845 字，常用繁體字都有，生僻字會缺字。上游 bridge 沒有實作補字（glyph push）。
- Responses provider 用 `store: false`，每輪重送完整對話，不保留前一輪的推理內容。
- 簡繁轉換只作用在送往裝置與 TTS 的文字。送給 LLM 的內容不轉，包括 ASR 結果、對話歷史，以及 `connection.py:695` 起注入的簡體 few-shot 範例。這些範例可能讓 LLM 偶爾輸出簡體，輸出端會再轉換。
- 預錄音檔的語音內容無法轉換，例如 `config/assets/` 下的 `wakeup_words_short.wav`、`max_output_size.wav`、`bind_not_found.wav`。對應字幕會轉成繁體。
- 一段文字只含「着、里、后、台」這類簡繁共用字時，視為繁體不轉換，例如「看着」會保留原樣。
