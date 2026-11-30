# Rust 版韌體規劃

目標是用 Rust 重寫整套韌體：裝置直連 OpenAI Realtime，並提供區網指令介面管理 Wi-Fi 清單。C++ 版（xiaozhi-esp32 加本 repo 的 patch）一開始當基準，Rust 版逐關追上；現在裝置跑的是 Rust 版。

## 前提

C3 只有約 400 KB SRAM、沒有 PSRAM，執行中可用 heap 約 60 到 100 KB。換語言不會多出記憶體。C++ 版遇到的當機（一次配置 19 KB 失敗）是 heap 碎片化，Rust 也要用同樣的設計避免：固定大小的小緩衝、串流處理、流量控制。Rust 能帶來的是記憶體安全、所有權讓並行程式比較不容易出錯，以及型別清楚的狀態機。

## 技術選擇

| 項目 | 選擇 | 依據 |
|---|---|---|
| 執行環境 | std，`esp-idf-svc` 0.54 系列，跑在 ESP-IDF v6.1 上 | esp-rs/esp-idf CI 有測 `riscv32imc-esp-espidf` 加 v6.1；no_std 路線的 I2S、Wi-Fi、ADC 仍是 unstable |
| 工具鏈 | 釘版 nightly 加 `rust-src`（`-Zbuild-std`），自建 Docker 映像，以 `espressif/idf:v6.1` 為底 | 上游 CI 釘 `nightly-2026-10-19`，註明新版 nightly 曾因 libc 變更編不過 |
| v6 設定 | `--cfg espidf_picolibc` | esp-idf-sys BUILD-OPTIONS.md |
| WebSocket | `EspWebSocketClient`，收送緩衝各 2 KB，超過的訊息分段送來由 `realtime.rs` 重組；語音訊息邊收邊解碼（見「記憶體分析與修正」） | 規劃時打算用 8 KB 緩衝，參考 esp-idf-svc issue #666（超過緩衝的訊框無法重組） |
| 音訊 codec | 透過 remote component `espressif/esp_codec_dev` 初始化 ES8311 | 有 S3 上的 Rust 前例（jmorille/esp32-s3-korvo2-rs） |
| 喚醒詞 | 自訓「你好亮亮」模型，`esp-tflite-micro` 1.4.3 加 `esp-micro-speech-features` 1.2.3（`components/xz_kws`），模型 `include_bytes!` 編進韌體 | 規劃時打算用 `espressif/esp-sr` 的 WakeNet，改變的原因見 docs/06 |
| 螢幕 | 自寫 SSD1306 驅動（`display.rs`）加 `embedded-graphics`；繁體字形表在編譯時產生，`include_bytes!` 編進韌體 | `u8g2-fonts` 只有簡體字集。assets 分區後來改存雲端記憶的快取 |

## 分關計畫

每一關都有過關條件，沒過就停下來重新評估，不往下堆功能。

| 關卡 | 內容 | 過關條件 | 結果 |
|---|---|---|---|
| R0 工具鏈 | 鎖版 Docker 映像，編出 C3 的 hello world，燒錄、讀 log | 映像可重現；hello world 開機正常 | 2026-11-28 通過 |
| R1 網路與直連 | Wi-Fi 三組預設 SSID 挑最強連線；wss 連 OpenAI，送 `session.update`，收送 G.711（先用固定音檔代替麥克風） | 能收到完整語音回覆；記錄連線前後與對話中的最低 free heap、largest free block，和 C++ 版比較 | 2026-11-28 通過 |
| R2 音訊 | ES8311 + I2S 全雙工；麥克風 24 kHz 轉 8 kHz μ-law 上傳，下行 μ-law 轉 24 kHz 播放；流量控制 | 實機一問一答有聲音；長回答不掉音、不當機 | 完成；下行後來改為 pcm24 |
| R3 指令介面 | 裝置上的指令伺服器（見下節），先做 Wi-Fi 清單管理 | 從主機用腳本新增、刪除、列出 Wi-Fi，重開機後生效 | 完成，改用 TCP 一行一個 JSON |
| R4 喚醒詞 | WakeNet9s FFI，「你好小智」 | 喚醒率與 C++ 版相當；heap 不低於 R1 量測值太多 | 改為自訓「你好亮亮」模型，見 docs/06 |
| R5 螢幕 | SSD1306、狀態列、繁體字幕、全家福相框、太陽圖示 | 畫面與 C++ 版相當 | 完成 |
| R6 收尾 | 按鍵、電量、省電、本機工具（音量、狀態）、`end_conversation`、閒置 15 秒回待命 | 連續使用一天無當機 | 按鍵、音量、`end_conversation`、閒置回待機已完成；電量與省電未做 |

R1 是第一個決策點：如果 Rust 版的最低 heap 比 C++ 版少太多，連 TLS 都放不下，就改成只在 C++ 版加指令介面，Rust 版暫停。

## Wi-Fi 指令介面

裝置在區網開一個 TCP 伺服器，一行一個 JSON，用來管理 Wi-Fi 清單（`rust/src/ctl.rs`，2026-11-29 實作）。

| 項目 | 做法 |
|---|---|
| 位址 | TCP 9001，mDNS 廣播 `liangliang.local`（`MDNS_HOSTNAME` 可改），服務 `_xz5cm-ctl._tcp` |
| 認證 | 連線後第一行必須是 `{"cmd":"auth","token":"..."}`。token 是 `device.env` 的 `CONTROL_TOKEN`，編進韌體；錯了等 1 秒後回錯誤並斷線。空的就不啟動 |
| 連線 | 同時只服務一個，每行上限 4 KB，閒置 120 秒斷線 |
| 清單 | 存 NVS（namespace `xz_ctl`），最多三組。開機時 NVS 清單與 `device.env` 的清單一起當候選，挑訊號最強的連。SSID 相同時只用 NVS 的密碼，所以 NVS 存了錯的密碼就連不上這個 SSID，要用 `wifi remove` 刪掉；燒錄合併映像也會清空 NVS |
| 套用 | `wifi.apply` 就是重新開機，開機時掃描並重新挑選 |

指令：

| 指令 | 回應 |
|---|---|
| `{"cmd":"status"}` | 版本、IP、目前 SSID、RSSI、free heap、最低 heap、開機秒數、是否待機、音量、雲端記憶開關、排程 |
| `{"cmd":"wifi.list"}` | `saved`（NVS）、`builtin`（device.env）、`connected`，不回傳密碼 |
| `{"cmd":"wifi.add","ssid":"...","password":"..."}` | 新增或更新一組；滿三組時回錯誤 |
| `{"cmd":"wifi.remove","ssid":"..."}` | 刪除一組 |
| `{"cmd":"wifi.set","networks":[...]}` | 整份換掉，最多三組 |
| `{"cmd":"wifi.scan"}` | 附近 AP 與訊號；對話中拒絕，避免中斷收發 |
| `{"cmd":"wifi.apply"}`、`{"cmd":"reboot"}` | 回應後重新開機 |
| `{"cmd":"volume","value":110}` | 喇叭音量 0 到 120，重開機回到 `SPEAKER_VOLUME` |
| `{"cmd":"schedule",...}` | 招呼與待機動畫的間隔與時段，存 NVS（見「招呼排程」）；不帶參數就回傳目前設定 |
| `{"cmd":"profile.mode","on":true}`、`{"cmd":"profile.refresh"}` | 開關雲端記憶、立刻重新讀取（docs/07） |
| `{"cmd":"anim","idea":"..."}`、`{"cmd":"anim.play","anim":{...}}` | 請模型畫一段動畫；直接播放一段動畫 JSON |
| `{"cmd":"greet"}` | 立刻做一次待機招呼；對話中不做 |
| `{"cmd":"screen.dump"}`、`{"cmd":"screen.show",...}` | 讀回目前畫面的 1 KB 點陣；切換畫面（截圖用） |

主機端用 `tools/ctl.sh`（容器內執行 `tools/ctl.py`，`--network host`）。它自己送 mDNS 查詢解析 `.local`，容器裡不需要 avahi。`wifi add <SSID>` 的密碼先找 `device.env` 裡同名的 `WIFI_n`，找不到才提示輸入，不出現在命令列歷史。

Wi-Fi 密碼在區網內不加密傳送，與原規劃的 `ws://` 相同。

實作時遇到的問題：`TcpStream::try_clone()` 在 ESP-IDF 回 `ENOSYS`（os error 88），lwIP 的 VFS 沒有實作 `dup`。改成讀寫共用同一個 stream 的參考。

記憶體：mDNS（espressif/mdns 1.15.1）與指令執行緒（5 KB stack）讓待機 free heap 少約 14 KB，對話中最低從 48.0 KB 降到 40.5 KB。

## 目錄

```
rust/
  Dockerfile          鎖版工具鏈（espressif/idf:v6.1 + nightly + espflash）
  build.sh            產生字形與圖示點陣、複製喚醒詞模型，再在容器內編譯，輸出 target/xiaoyou-merged.bin
  build.rs            由 device.env 產生 config.rs，帶入 build.sh 產生的點陣
  partitions.csv      4 MB 分割表
  components/         C shim：xz_audio（ES8311、I2S）、xz_kws（TFLite Micro）
  assets/             編進韌體的提示音（clips/）與喚醒詞模型（kws/）
  src/
    main.rs           開機、待機狀態機、麥克風與按鍵執行緒
    session.rs        一次對話的收發與狀態切換
    realtime.rs       OpenAI Realtime 協定與事件解析
    tools.rs          給模型呼叫的工具、常駐網路執行緒
    web.rs            網路查詢（Responses API web_search）
    voice.rs          gpt-audio 清唱與招呼台詞
    anim.rs           LLM 動畫的請求、串流解析與檢查
    music.rs          音樂盒
    profile.rs        雲端個性與記憶（docs/07）
    audio.rs          ES8311、I2S、音量
    player.rs         常駐播放執行緒
    g711.rs           μ-law 編解碼與 3 倍重取樣
    resample.rs       24 kHz 轉 16 kHz
    kws.rs            喚醒詞偵測與聲音檢查（docs/06）
    barge.rs          打斷說話偵測
    ui.rs             畫面執行緒、中文字形、動畫播放
    display.rs        SSD1306 驅動與截圖快照
    wifi.rs           多 SSID 掃描與連線
    ctl.rs            指令介面（TCP 9001）
    quad.rs           轉達四足機器人（quad_control 工具，docs/08）
    record.rs         錄音埠（TCP 9000）
    heapwalk.rs       heap 區塊診斷
```

金鑰、Wi-Fi 密碼、控制 token 一樣由 `device.env` 在建置時產生，只存在 `rust/target/`，不進版控。

## 進度

### R0 工具鏈（2026-11-28 通過）

- 映像 `xz5cm-rust:nightly-2026-10-19`：`espressif/idf:v6.1` 加 `rustc 1.101.0-nightly (2026-10-18)`、`rust-src`、`rustfmt`、`ldproxy 0.3.5`、`espflash 4.7.0`、`libclang-dev`。
- bindgen 需要 libclang 與 rustfmt，minimal profile 沒有，要另外裝。
- 自訂分割表要寫容器內的絕對路徑（`/work/partitions.csv`），esp-idf-sys 會在自己產生的專案目錄裡解析相對路徑。
- hello 在 C3 開機正常，未開 Wi-Fi 時 free heap 325,652 bytes。

### R1 網路與直連（2026-11-28 通過）

用預錄的 μ-law 問句代替麥克風，模擬播放執行緒以每秒 8000 bytes 消化語音。

| 階段 | free heap | 最低 | 最大連續區塊 |
|---|---|---|---|
| 開機 | 272,900 | | 139,264 |
| Wi-Fi 連線後 | 217,552 | 213,496 | 114,688 |
| TLS 連上 OpenAI | 184,576 | 169,556 | 114,688 |
| 對話中（含 6 格語音緩衝） | 156,092 | 138,404 | 114,688 |

結果：繁體轉錄正確，`self_get_device_status` 工具呼叫與回填正確，收到 9.2 秒語音（73,600 bytes），app 1.41 MB。

過程中處理的問題：

| 問題 | 原因 | 處理 |
|---|---|---|
| TLS 握手失敗，`tls_error_code=12288`（`MBEDTLS_ERR_X509_FATAL_ERROR`） | `api.openai.com` 的憑證鏈要驗交叉簽署根憑證，Rust 版預設沒開 | `CONFIG_MBEDTLS_CERTIFICATE_BUNDLE_CROSS_SIGNED_VERIFY=y`（C++ 版本來就有） |
| `ws::client` 被條件編譯排除 | 需要 `espressif/esp_websocket_client` 元件；加進 `Cargo.toml` 後 esp-idf-sys 用了快取 | `[[package.metadata.esp-idf-sys.extra_components]]` 加 1.8.0，`cargo clean -p esp-idf-sys` |
| 送問句途中卡死，`Could not lock ws-client` | esp_websocket_client 執行回呼時持有 client 鎖；回呼卡在滿的 channel 上，主程式 send 拿不到鎖 | 控制事件走無上限 channel；語音走有上限 channel，只由不呼叫 send 的播放執行緒消化 |
| 回覆被 `cancelled` | 問句中間停頓，server VAD 先開始回覆，後半句被當成插話 | `cancelled` 的回覆不算數，繼續等下一段 |
| 大量 `ESP_ERR_INVALID_ARG` 事件 | esp_websocket_client 1.8 新增的事件 esp-idf-svc 不認得 | 降為 debug 記錄 |

## 記憶體分析與修正（2026-11-29）

症狀：喚醒後對話，第一次回覆就重開機，log 為 `memory allocation of 2880 bytes failed` 或 `25600 bytes failed`。

用 `riscv32-esp-elf-addr2line` 解當機時的 stack，停在 `serde_json::from_slice::<RawEvent>` 裡的 `Cow<str>::deserialize → StringVisitor`。

| 原因 | 說明 | 修正 |
|---|---|---|
| 語音在 RAM 存兩份 | PCM 24 kHz 的 `response.output_audio.delta` 一則約 25.8 KB。先整則重組（28 KB 緩衝），解析時 `delta` 又複製一份。serde 只有在欄位型別直接是 `Cow<str>` 時才借用緩衝，`Option<Cow<str>>` 一律複製 | 語音訊息改為串流解碼：找到 `"delta":"` 後每 3,840 個 base64 字元（60 ms）解碼送出。其餘欄位改成 `Cow<str>` |
| 第一段太短 | WebSocket 第一段有時不到 200 bytes，還沒出現 `"delta":"`，整則退回重組，緩衝撐到 32 KB | 前 4 KB 內每收一段都重新找標記 |
| 喚醒詞 arena 時機 | 28 KB arena 在 TLS 握手時仍佔用，對話結束時又在連線釋放前配置回來，造成碎片 | 連線前釋放，連線完全關閉後才配置 |
| 網路查詢回應過大 | 預設設定下模型搜 4 到 5 次，22 到 29 秒，回應 30 到 39 KB | `reasoning.effort=low`、`max_tool_calls=2`，改用 SSE 只收 `output_text.delta`：6 到 10 秒 |

一併修正的行為問題：

- 回覆被取消（`cancelled`）時不收尾，說話狀態永遠卡住；現在一樣回到聆聽，另加 20 秒無語音的保險。
- 喚醒詞 frontend（降噪、PCAN）從零狀態開始需要時間收斂，開機後約 2 秒會誤觸發；初始化與恢復後前 3 秒不判定。

驗證：`tools/realtime/e2e_speaker.py` 用筆電喇叭播合成語音給裝置聽，從序列埠 log 等反應。6 輪（新聞、天氣、Wi-Fi 各 2 次）全部完成，查詢 4/4 成功，全程 heap 最低 47.7 KB（修正前最低 8 KB 後當機）。

每次對話結束後 free heap 約少 1 KB 的問題，見下節「記憶體洩漏（2026-11-29）」。

## 中文畫面與動畫（2026-11-29）

畫面改由獨立執行緒繪製（`rust/src/ui.rs`），其他執行緒用 `Ui::show` 切換。聆聽與說話時每 220 ms 換一張動畫。

| 項目 | 做法 |
|---|---|
| 中文字 | Fusion Pixel Font 12px 等寬台灣字形（SIL OFL 1.1），鎖版容器 `xz5cm-fontgen:1` 下載並驗 SHA-256 |
| 字形表 | `tools/scripts/make_oled_ui.py` 收集 `ui.rs` 雙引號字串裡的字加上可列印 ASCII，每字 30 bytes，依碼位排序，裝置端二分搜尋。2026-11-30 建置時 140 字、4,200 bytes |
| 動畫 | 同一支腳本畫耳朵（聲波由外往內，0 到 3 道）與嘴巴（閉、半開、全開、半開，聲波往外），各 4 張 48×34 |
| 版面 | 左邊全家福 64×64；右邊上方動畫，下方一行中文狀態。待機時右邊是放大兩倍的「亮亮」與「待機中」 |

第一次上機時開機就當機（`Stack protection fault`）：`Display` 內含 1 KB 畫面緩衝，整個移進畫面執行緒時在 stack 上複製了幾份，超過 3 KB stack。改成畫面緩衝放 heap、stack 4 KB 後正常。端對端測試 2 次對話（含網路查詢）完成，heap 最低 47.5 KB，與改版前相同。

## 唱歌實測（2026-11-29）

`tools/realtime/sing_probe.py` 用文字請 `gpt-realtime-2.1`（聲線 `marin`）唱歌，存下 24 kHz 語音並用自相關法估計音高。

| 指示 | 請求 | 結果 |
|---|---|---|
| 現行 `instructions.txt` | 小星星、周杰倫〈晴天〉 | 2 次都回答「我不能唱或哼」，改用念的 |
| 加上「請你唱歌時就真的用唱的」 | 小星星 | 唱出來了，音高穩定段比例 70%（念的時候約 22% 到 29%） |
| 同上 | 生日快樂、兩隻老虎、〈晴天〉、即興月亮兒歌 | 4 次都拒絕 |

7 次只有 1 次真的唱。拒唱是模型本身的行為，prompt 只能偶爾改變。

所以唱歌改成音樂盒（`rust/src/music.rs`）：

| 項目 | 做法 |
|---|---|
| 曲目 | 公版兒歌：小星星、兩隻老虎、生日快樂、小蜜蜂、瑪莉有隻小綿羊，用簡譜字串記錄 |
| 合成 | 整數運算（C3 沒有 FPU）：256 點正弦表、相位累加，基音加 2、3 倍頻，起音 3 ms、衰減時間常數約 0.4 秒，最多 4 個音同時響 |
| 音域 | `1` 是 C6。用 C5 時，小喇叭播出的基音比 2 倍頻弱 |
| 流程 | 當時的做法：模型先說「我來唱某某給你聽」再呼叫 `sing`。裝置等這句播完才開始播旋律，播放期間不上傳麥克風、畫面顯示「唱歌中」。播完才回填工具結果，模型接著問主人喜不喜歡。現在 `sing` 改由 gpt-audio 清唱，音樂盒是另一個工具 `music_box`（見「清唱、招呼台詞與截圖」） |

驗證：用筆電喇叭播「請你唱小星星給我聽」，同時從錄音埠（TCP 9000）錄下裝置麥克風的聲音，逐音偵測頻譜峰值。42 個音的音高與順序都正確，間隔 0.6 秒，符合 100 bpm。這次對話的 heap 最低 42.7 KB，錄音埠串流也在執行。

## 記憶體洩漏（2026-11-29）

症狀：連續對話時，每輪結束的 free heap 約少 1 KB（8 輪從 143,444 降到 136,720 bytes）。閒置 3 分鐘後回升約 1.1 KB，之後不再變化。所以約一半是 TCP 連線的 TIME_WAIT（約 2 分鐘後釋放），另一半是真的洩漏，每輪約 500 bytes。

### 找法

`device.env` 設 `HEAP_WALK=1`，韌體每次對話結束 30 秒後用 `heap_caps_walk` 列出所有使用中的區塊（位址、大小、開頭 8 bytes）。`tools/scripts/heapwalk_diff.py` 比對多次走訪，找出「新出現、之後每次都還在」的區塊。每輪固定多出這些：

| 區塊 | 每輪 | 判讀 |
|---|---|---|
| 84 bytes | 6 | FreeRTOS mutex（Queue_t） |
| 12 bytes | 約 5 | ESP-IDF pthread mutex 的包裝，內容是指向 84 bytes 區塊的指標 |
| 64 bytes | 4 | 開頭 `01 00 00 00 01 00 00 00`，Rust `Arc` 的 strong=1、weak=1 |
| 12 到 20 bytes | 2 | 字串 `player`、`search`，執行緒名字 |

### 原因

Rust std 在 ESP-IDF 上，每建立再結束一條執行緒，會留下這條執行緒的 `Thread` 物件（名字、parker 的 mutex 與 condvar）。開機時實驗：

| 實驗 | 5 條執行緒後少掉的 heap |
|---|---|
| 具名、join | 1,120 bytes |
| 不具名、不 join | 880 bytes |
| 不具名、呼叫 `thread::current()` 後 join | 880 bytes |

每條約 176 bytes，具名的多一個名字字串。當時每次對話會建立三條執行緒：喚醒提示音、播放、網路查詢。

另外，WebSocket 回呼在 esp_websocket_client 建立的 C task 裡執行。語音 channel 滿時 `SyncSender::send` 會阻塞，std 會替這條 task 建立 `Thread` 物件；連線關閉時 task 被刪除，這份物件也不會釋放。

ESP-IDF 在 pthread 結束時會呼叫 pthread key 的 destructor（`pthread_exit` → `pthread_internal_local_storage_destructor_callback`），為什麼 std 的 `Thread` 物件仍沒有釋放，還沒追到 std 內部。

### 修正

| 修正 | 說明 |
|---|---|
| 播放改成常駐執行緒 | `rust/src/player.rs`，提示音與對話語音都經由工作佇列交給它 |
| 網路查詢改成常駐執行緒 | `tools::spawn_searcher`，對話中送 `SearchJob` |
| 語音送進 channel 改用 `try_send` | 滿了就 sleep 10 ms 再試，只用到 vTaskDelay，不會替 C task 建立 `Thread` 物件 |
| 常駐執行緒的 stack 依實測縮小 | 用 `uxTaskGetStackHighWaterMark` 量測，留 2 KB 以上餘裕 |

stack 實測：

| 執行緒 | 原本 | 最多用到 | 改為 |
|---|---|---|---|
| 麥克風（含喚醒詞推論） | 12 KB | 約 2.4 KB | 6 KB |
| 網路查詢（含 TLS 握手） | 10 KB | 約 4.4 KB | 7 KB |
| 播放 | 4 KB | 約 1 KB | 3 KB |

### 驗證

6 輪對話（都有網路查詢）的對話結束 free heap 為 125,480、125,288、125,216、125,308、125,324、125,180 bytes，heap walk 比對沒有跨輪留下的新區塊。縮小 stack 後再跑 4 輪（含唱歌），對話結束 free heap 為 135,732、135,336、135,308、135,612 bytes，對話中最低 48.0 KB（修正前 41 到 47 KB）。

網路查詢的結果另外會去掉 markdown 連結：模型偶爾仍會附上 `([來源](網址))`，念出來是一串網址。

## 清唱、招呼台詞與截圖（2026-11-29）

### 哪個模型會唱

用文字請各模型唱〈小星星〉等公版兒歌（`tools/realtime/sing_probe.py`、`sing_compare.py`），以音高穩定比例（相鄰 40 ms 差小於 0.5 半音）判斷，念的約 20% 到 30%：

| 模型 | API | 結果 |
|---|---|---|
| `gpt-audio-1.5` | Chat Completions | 4/4 都唱，穩定比例 59% 到 75% |
| `gpt-audio` | Chat Completions | 4/4 都唱，56% 到 74% |
| `gpt-audio-mini` | Chat Completions | 用念的，30% |
| `gpt-4o-mini-tts` | TTS | 有抑揚、不算唱，41% |
| `gpt-realtime-2.1` | Realtime | 7 次只唱 1 次 |
| `gpt-realtime-2`、`1.5`、`mini`、`2.1-mini` | Realtime | 多半拒唱或只唱一兩句 |

OpenAI 目前沒有音樂生成模型。

### 做法

| 項目 | 做法 |
|---|---|
| 清唱 | Realtime 模型先說「我來唱…」再呼叫 `sing`。網路執行緒呼叫 `gpt-audio-1.5`（`stream: true`、`pcm16`），語音接在同一條播放佇列；唱完回填工具結果，模型接著問主人喜不喜歡。失敗時模型可改用 `music_box` |
| 串流解析 | 一個 SSE 事件可長達 39 KB（base64 語音），不按行讀：在位元組流裡找 `"data":"`，交給 `AudioStream` 邊收邊解碼（`rust/src/voice.rs`） |
| 招呼台詞 | `firmware/idle_lines.txt` 一行一句，編進韌體，開機從隨機一句開始依序輪流。念之前先釋放喚醒詞記憶體，念完才連 Realtime，避免兩條 TLS 同時建立；連不上網路就播內建提示音 |
| 照稿念 | 直接把台詞給 `gpt-audio-1.5` 時，問句會被當成問題回答（2 次都是）。改成「請念出引號裡的台詞，不要回答它：「…」」後 8/8 一字不差 |
| 截圖 | `display.rs` 每次送出畫面時留一份 1 KB 快照，指令介面 `screen.dump` 以 base64 傳回，`screen.show` 切換畫面；`tools/screenshot.sh` 轉成 PNG 與 GIF，全家福預設遮掉 |

### 記憶體

第一次清唱失敗：`Dynamic Impl: alloc(16749 bytes) failed`。mbedTLS 動態緩衝要為 gpt-audio 的 TLS 記錄配置約 16.7 KB 連續記憶體，而 Realtime 連線同時開著，heap 最低掉到 8.5 KB。這次沒有當機，清唱回報失敗、模型照常回話。

| 調整 | 省下 |
|---|---|
| 語音佇列 6 格改 4 格：清唱時生產端比播放快，佇列一直是滿的，每格 2.9 KB | 約 5.8 KB |
| 錄音埠改成 `RECORD_PORT=1` 才建立 | 4 KB stack 與 socket |
| 依實測縮小 stack：主執行緒 8 → 5.5 KB、麥克風 6 → 4.5 KB、畫面 4 → 3 KB（畫動畫時加回 3.5 KB） | 約 5 KB |

調整後的 stack 剩餘（實測）：主執行緒 2.8 KB、網路 2.0 KB、麥克風 2.2 KB、畫面 1.9 KB、指令 2.3 KB、播放 2.0 KB、WebSocket task 1.2 KB（8 KB，未調整）。清唱〈小星星〉17.8 秒，heap 最低 31.3 KB；招呼台詞 2.9 到 3.6 秒。

## 畫動畫、打斷說話、招呼排程（2026-11-29）

### 畫動畫

`rust/src/anim.rs` 呼叫 Responses API（`gpt-5.5`、`reasoning.effort: none`、JSON schema strict），schema 是 `{title, ms, loops, frames: [[string]]}`，每個圖形一行字串：

| 指令 | 參數 |
|---|---|
| `L` | 線 x1 y1 x2 y2 |
| `R` | 矩形 x y w h f |
| `C` | 圓 cx cy r f |
| `E` | 橢圓 cx cy rx ry f |
| `T` | 三角形 x1 y1 x2 y2 x3 y3 f |
| `P` | 點 x y |
| `S` | 文字 x y 英數字（FONT_6X10） |

`f` 是 1 實心、0 空心。解析後限制每格 32 個圖形。當時最多 8 格、每格 80 到 600 ms、整段最多播 15 秒；加長後改為最多 16 格、每格 80 到 800 ms、最多 30 秒（見下一節）。畫面執行緒畫圓、三角形與文字時 stack 實測只剩約 1 KB，所以從 3 KB 加到 3.5 KB。畫面執行緒用 embedded-graphics 畫在 1 KB 畫面緩衝，播放中收到的狀態切換等播完再顯示。

同一個主題的實測：

| 模型 | 筆電耗時 | 圖形數 | 備註 |
|---|---|---|---|
| `gpt-5.5`，每個圖形一個 JSON 物件 | 10 到 16 秒 | 每格 10 到 18 個 | 回應 7 到 9 KB |
| `gpt-5.5`，一行字串 | 8 到 10 秒 | 每格 14 到 16 個 | 回應約 5 KB，採用 |
| `gpt-5.4-mini`，一行字串 | 3 到 5 秒 | 每格 8 到 11 個 | 貓只剩一團實心形狀 |

ESP32 上用 `gpt-5.5` 實測 13 到 17 秒。待機隨機動畫從 28 個主題隨機挑一個。

### 打斷說話

`rust/src/barge.rs`。`audio::write` 記錄送進喇叭的最大均方值，麥克風執行緒每 60 ms 比較：

1. 第一版比「麥克風比喇叭大聲多少」：音量 110 時只放回音，麥克風就有 85 到 89 dB，喇叭 74 到 77 dB，比值學不到穩定值，一直誤判。
2. 改成只在空檔聽：喇叭最近 180 ms 沒出聲、麥克風比底噪高 15 dB 且大於 47 dB、連續 3 格（180 ms）。底噪下降立即跟上、上升每格 0.1 dB。一開始要求 300 ms 空檔加 3 格，講故事時很少碰到那麼長的空檔；縮成 180 ms 加 2 格後，兩輪測試都停得下來，但有一次在一句話播完後被房間裡短促的聲音觸發（46、53、54 dB 逐格上升，不像回音尾巴），所以連續格數回到 3 格。

觸發後：`audio::MUTE_OUTPUT` 丟掉之後要播的聲音（舊回覆、清唱、音樂盒）直到下一個 `response.created`；送 `response.cancel`；`tools::STREAM_CANCEL` 讓正在串流的 gpt-audio 停止；補送最近 300 ms 的 μ-law，伺服器 VAD 才抓得到語音開頭。

### 招呼排程

招呼只在台灣時間 8 點到 21 點、待機 20 分鐘沒對話時出現，每次對話結束都重新計時。`tools/ctl.sh schedule <招呼分鐘> <動畫分鐘> <開始> <結束>` 存進 NVS 鍵 `schedule`（u32，四個 byte），開始大於結束表示跨午夜。

## 動畫加長：串流邊收邊畫與重播（2026-11-30）

家人希望動畫長一點。把規則從 3 到 6 格改成 8 到 12 格的小故事後，筆電上 `gpt-5.5` 要 14 到 19 秒，ESP32 上 24 到 25 秒，收完才播要乾等太久。

改成串流（`stream: true`）：`anim::FrameScanner` 在持續變長的輸出文字裡找 `"frames":[` 之後已經寫完的 `[...]`，每收完一格就加進 `Arc<Mutex<Live>>`，畫面執行緒同時一格一格畫；收完後用完整 JSON 重新解析，再正常速度播 `loops` 次（最多 30 秒）。

| 項目 | 實測 |
|---|---|
| 第一格出現 | 工作開始後約 7.6 秒（含 TLS） |
| 之後每一格 | 約 1.8 秒 |
| 全部收完 | 24 到 25 秒，10 到 12 格 |
| 待機時 heap 最低 | 39 KB |

其他改動：

- 規則加「圖形不能旋轉，只做移動、放大縮小或局部變化」。沒有這條時，火箭傾斜飛行的幾格被三角形拼成一團。
- `draw_animation` 加 `replay` 參數：主人說沒看到時重播上一段（JSON 存在 `anim::LAST`），不連網。實測在「我剛剛沒看到，可以再給我看一次嗎」之後立刻重播。之前模型會重畫一段新的，又等 20 秒。
- 網路執行緒忙碌時（畫圖、清唱、查詢）不計入對話閒置的 15 秒。
- 指令介面 `anim.play` 直接播放一段動畫 JSON（一行上限改為 4 KB），`tools/screenshot.sh --anim-file` 播放並截成 GIF。
- 時序圖 `docs/img/rust-drawing.svg`（`tools/diagrams/gen_rust_diagrams.py` 產生）。

## Wi-Fi 冷開機連線與網路資訊畫面（2026-11-30）

斷電再上電後連 Wi-Fi 特別慢，有時一直停在「連接 Wi-Fi」。log 顯示第一次認證 20 ms 就被拒（`auth -> init`，原因碼 202 `WIFI_REASON_AUTH_FAIL`），第二次就成功。原本 `BlockingWifi::connect` 只呼叫一次 `esp_wifi_connect`，驅動在認證失敗後不會自己重試，於是白等滿 15 秒（esp-idf-svc 的 `CONNECT_TIMEOUT`）；清單裡沒有別的 AP 時 `run()` 回傳錯誤，裝置就停在那裡。

| 修正 | 效果 |
|---|---|
| 訂閱 `WifiEvent::StaDisconnected`，收到就重試，每個 AP 3 次；都失敗就重新掃描，直到連上 | 認證失敗後約 0.4 秒重試；手機熱點比亮亮晚開也連得上 |
| `ClientConfiguration` 指定掃到的 BSSID、頻道與 `ScanMethod::FastScan` | 預設的 `CompleteScan` 每次連線前都掃全部頻道，約 2.4 秒 |

| 情況 | Wi-Fi 啟動到連上 |
|---|---|
| 修正前，冷開機 | 第一次認證失敗時等 15 秒後放棄 |
| 只加重試，冷開機 | 12.6 秒 |
| 兩項都改，冷開機 2 次 | 3.7、3.8 秒（上電到連上約 7.4 秒），都是第一次就成功 |

熱點的加密是 `WPA2Personal`，不是 WPA3。第一次認證為什麼偶爾被拒還沒查到，今天錄到 2 次。

沒接 USB 時看不到 log，所以畫面在開機連上 Wi-Fi（停 5 秒）、連線中、出錯（停 10 秒）時整頁顯示 AP、訊號、IP 與 MAC，出錯時多一行英數原因（`Wi-Fi lost`、`connect timeout, ws closed`、`OpenAI <錯誤碼>`）。

序列埠監看原本一開埠就重置晶片（`rst:0x15 USB_UART_CHIP_RESET`）：ESP32-C3 的 USB Serial/JTAG 在 RTS 高、DTR 低時重置，Linux 開埠時兩者都拉高，`serial_monitor.py` 先放 DTR 就經過了重置狀態。改成先放 RTS 再放 DTR 後不再重置，才錄得到真正的冷開機 log。
