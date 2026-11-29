# xiaozhi-5cm

一台 5 公分大小的 ESP32-C3 語音機器人，名字叫「亮亮」。硬體是 xiaozhi 的 `xmini-c3-v3` 板子，本 repo 用 Rust 重寫韌體，讓它直接連 OpenAI Realtime API 對話，不經過筆電或自架伺服器。

說「你好亮亮」叫醒它。喚醒詞模型是自己訓練的小型模型，在裝置上離線執行，聲音不會上傳。待機時螢幕顯示全家福相框。

## 功能

| 功能 | 做法 |
|---|---|
| 喚醒詞「你好亮亮」 | 自訓 int8 模型（22 KB），TensorFlow Lite Micro 在裝置上每 100 ms 推論一次。第二版模型的訓練資料加入敲擊聲，不會被鍵盤聲誤觸發；另有「像不像說話」的檢查當保險 |
| 語音對話 | OpenAI Realtime `gpt-realtime-2.1`，聲線 `marin`。上傳 8 kHz μ-law，下行 24 kHz PCM。轉文字（只用在 log）用 `gpt-transcribe` |
| 網路查詢 | 模型呼叫 `web_search` 工具時，裝置另外呼叫 Responses API（`gpt-5.5` 加 web search），約 6 到 10 秒 |
| 唱歌 | 清唱：說「唱某某歌」，裝置呼叫 `gpt-audio-1.5` 串流清唱，約 1 秒後開始。音樂盒：五首公版兒歌（小星星、兩隻老虎、生日快樂、小蜜蜂、瑪莉有隻小綿羊），旋律在裝置上即時合成，只有曲調 |
| 裝置工具 | 查詢 Wi-Fi 與音量、調整音量（0 到 120，100 以上是數位加強）、主人道別時結束對話 |
| 螢幕 | 128×64 單色 OLED。左邊全家福，右邊中文狀態；聆聽時有耳朵動畫，說話時有嘴巴動畫 |
| 畫動畫 | 說「畫一隻跳舞的貓」，模型呼叫 `draw_animation`，裝置請 `gpt-5.5` 用線、矩形、圓、橢圓、三角形、點、英數字編排 3 到 6 格動畫，在全螢幕播放約 5 到 15 秒。從要求到開始播約 15 秒。待機時每 30 分鐘也會隨機畫一段 |
| 打斷說話 | 亮亮說話時主人開口，它會在下一個句間空檔停下來改聽主人說（見下方「實測紀錄」） |
| 提示音與招呼 | 開機歡迎音、喚醒回應。待機 20 分鐘沒人說話會主動招呼（台灣時間 8 點到 21 點），台詞依 `firmware/idle_lines.txt` 的 10 句輪流，由 `gpt-audio-1.5` 念出；連不上網路時播內建的「有人在嗎～我是亮亮」。間隔與時段可用 `tools/ctl.sh schedule` 改 |
| Wi-Fi | `device.env` 最多三組，另可從筆電用指令介面新增三組，開機時連訊號最強的一組 |
| 個性 | 基本個性在 `firmware/soul.md`（天真活潑、好奇、愛問為什麼），編進韌體；開雲端記憶時，試算表 `soul` 分頁 A1 的個性接在後面並優先 |
| 雲端記憶 | 家人檔案與亮亮的筆記存在家人自己的 Google 試算表，經 Apps Script 讀寫。待機時讀進 flash，對話開始時帶入；主人說出喜好、生日等，模型自己記下，滿了會自己整理舊的。可用 `tools/ctl.sh profile on/off` 開關（見 [docs/07](docs/07-cloud-memory.md)） |
| 指令介面 | TCP 9001 一行一個 JSON，mDNS 名稱 `liangliang.local`，查狀態與管理 Wi-Fi |

## 架構

<p align="center"><img src="docs/img/rust-architecture.svg" width="100%" alt="亮亮 Rust 韌體模組與資訊流：麥克風經重取樣進喚醒詞模型，觸發後對話流程經 WebSocket 連 OpenAI Realtime，下行語音由播放執行緒寫進音訊驅動；網路查詢、畫面、Wi-Fi 指令介面與錄音埠各自常駐，每個模組標出所在執行緒與 stack"></p>

金鑰和 Wi-Fi 帳密在編譯時從 `device.env` 寫進韌體。裝置開機後只需要 Wi-Fi，USB 只在燒錄和看 log 時用到，平常可以改用充電頭或行動電源供電。

韌體分成幾條執行緒，都在開機時建立。Rust std 在 ESP-IDF 上每條執行緒結束後會留下約 200 bytes，所以對話中不建立新執行緒：

| 執行緒 | 工作 |
|---|---|
| 控制（主執行緒） | 待機、觸發、對話流程與狀態切換 |
| 麥克風 | 每 60 ms 讀一次。待機時做喚醒詞偵測，對話聆聽中上傳語音 |
| 播放 | 把提示音、下行語音與清唱寫進 I2S |
| 畫面 | 切換畫面，聆聽與說話時每 220 ms 換一張動畫 |
| 網路 | 網路查詢（Responses API）與 gpt-audio（清唱、招呼台詞），結果回填給 Realtime |
| Wi-Fi 指令介面 | TCP 9001，一次服務一個連線 |
| 錄音埠 | TCP 9000，筆電連上時串流 16 kHz PCM；`RECORD_PORT=1` 才建立 |

C3 沒有 PSRAM，連上 Wi-Fi 後可用 heap 約 200 KB，TLS 連線與喚醒詞模型會搶這塊記憶體。所以對話開始前會先釋放喚醒詞模型的記憶體，對話結束後再配置回來。下行語音也是一邊收一邊解碼，不整則存下來。細節見 [docs/05-rust-plan.md](docs/05-rust-plan.md)。

## 一輪對話怎麼走

<p align="center"><img src="docs/img/rust-conversation.svg" width="100%" alt="一輪對話的通訊時序：喚醒、連上 OpenAI Realtime、一問一答、網路查詢、唱歌、結束對話，各執行緒與雲端服務之間的訊息"></p>

圖由 `tools/diagrams/gen_rust_diagrams.py` 產生，改模組或流程時改腳本再重新產生。

## 實測數字

| 項目 | 值 | 來源 |
|---|---|---|
| 喚醒到連上 OpenAI | 約 3.5 秒，期間播放喚醒提示音 | 序列埠 log「OpenAI 就緒」 |
| 講完話到第一段語音 | 約 0.4 到 0.6 秒 | [docs/04](docs/04-native-openai.md) |
| 網路查詢 | 6 到 10 秒 | 端對端測試 |
| 對話中最低 free heap | 約 40 KB；清唱時兩條 TLS 連線同時開，約 31 KB | 端對端測試 |
| 清唱 | 約 1 秒開始出聲，一段 18 到 21 秒 | 端對端測試 |
| 連續對話的 heap | 每輪結束時相差 ±150 bytes 內，沒有累積 | 端對端測試，見 docs/05 |

## 使用步驟

需求：Linux、Docker。所有編譯、燒錄、序列埠監看都在容器內進行。

### 1. 建立工具映像

```bash
docker build -t xz5cm-rust:nightly-2026-10-19 - < rust/Dockerfile   # ESP-IDF v6.1 + 釘版 Rust nightly
docker build -t xz5cm-imgtool:1 tools/imgtool                         # 圖片轉 OLED 點陣
docker build -t xz5cm-fontgen:1 tools/fontgen                         # 中文字形與動畫點陣
tools/build-esptool-image.sh                                          # esptool 5.7.0
```

### 2. 設定

```bash
cp device.env.example device.env
chmod 600 device.env
# 編輯 device.env：OPENAI_API_KEY、WIFI_1_SSID、WIFI_1_PASSWORD 等
```

| 變數 | 用途 |
|---|---|
| `OPENAI_REALTIME_MODEL`、`OPENAI_REALTIME_VOICE` | 對話模型與聲線，預設 `gpt-realtime-2.1`、`marin` |
| `OPENAI_OUTPUT_AUDIO` | 下行語音：`pcm24`（預設，音質好）或 `pcmu`（電話音質，資料量小） |
| `OPENAI_SEARCH_MODEL` | 網路查詢用的模型，預設 `gpt-5.5` |
| `WIFI_1_*` 到 `WIFI_3_*` | 最多三組 Wi-Fi。SSID 前後有空白要照實填，整個值用雙引號包起來 |
| `IDLE_CALL_MINUTES`、`ACTIVE_HOURS` | 待機多久主動招呼（0 = 關閉），以及允許招呼與待機動畫的時段（台灣時間）。開機預設值，用 `tools/ctl.sh schedule` 改過就以裝置上存的為準 |
| `ANIM_IDLE_MINUTES`、`ANIM_MODEL` | 待機隨機動畫的間隔（預設 30 分鐘，0 = 關閉）與編排動畫的模型（預設 `gpt-5.5`） |
| `SPEAKER_VOLUME` | 開機音量 0 到 120，預設 110。0 到 100 由 codec 調整，100 以上數位放大（每 10 加 3 dB）並軟限幅，越大越容易失真 |
| `KWS_THRESHOLD` | 喚醒詞門檻 0 到 255，預設 240（第二版模型）。越低越容易叫醒，也越容易誤觸發 |
| `OPENAI_TRANSCRIBE_MODEL` | Realtime 裡的語音轉文字，預設 `gpt-transcribe`（`gpt-4o-mini-transcribe` 2027-02-26 停用） |
| `GPT_AUDIO_MODEL` | 清唱與招呼台詞用的模型，預設 `gpt-audio-1.5` |
| `PROFILE_URL`、`PROFILE_SECRET` | 雲端個性與記憶的 Apps Script 網址與密碼，空的就不啟用，安裝見 [docs/07](docs/07-cloud-memory.md) |
| `RECORD_PORT` | `1` 開啟錄音埠（TCP 9000），收集喚醒詞樣本時才開，預設關閉省記憶體 |
| `CONTROL_TOKEN`、`MDNS_HOSTNAME` | Wi-Fi 指令介面的 token（空的就不啟動）與 mDNS 名稱，預設 `liangliang` |

給模型的指示放在 `firmware/instructions.txt`，編譯時一起寫進韌體。

### 3. 備份出廠韌體

第一次燒錄前一定要做：

```bash
mkdir -p backup
docker run --rm --device /dev/ttyACM0 --group-add dialout --user $(id -u):$(id -g) \
  -v "$PWD/backup":/work/backup xz5cm-esptool:5.7.0 \
  esptool -p /dev/ttyACM0 -b 921600 read-flash 0 ALL backup/factory.bin
```

### 4. 編譯與燒錄

```bash
# 選用：放一張照片當待機相框，沒有就顯示太陽圖示
cp ~/path/to/family.png assets/private/family.png

rust/build.sh                                  # 產出 rust/target/xiaoyou-merged.bin
firmware/flash.sh rust/target/xiaoyou-merged.bin
```

### 5. 對話

開機時會播歡迎音，接著連 Wi-Fi，畫面出現全家福就是待機了。開機後前 3 秒喚醒詞還在暖機，不會觸發。

說「你好亮亮」，聽到回應後就可以發問。15 秒沒人說話，或跟它說「拜拜」，就會回到待機。

看序列埠 log（不重置裝置）：

```bash
docker run --rm -it --device /dev/ttyACM0 --group-add dialout --user $(id -u):$(id -g) \
  -v "$PWD/tools/scripts":/s:ro xz5cm-esptool:5.7.0 python -I /s/serial_monitor.py /dev/ttyACM0 3600
```

### 6. 換 Wi-Fi

不用重新編譯：從同一個區網的筆電執行。

```bash
tools/ctl.sh status                  # IP、目前的 Wi-Fi、訊號、記憶體
tools/ctl.sh wifi scan               # 附近的 AP
tools/ctl.sh wifi add "新的 SSID"     # 密碼先找 device.env 同名的 WIFI_n，找不到會提示輸入
tools/ctl.sh wifi list
tools/ctl.sh wifi apply              # 重新開機，挑訊號最強的一組連線
tools/ctl.sh volume 115              # 喇叭音量 0 到 120，重開機回到 SPEAKER_VOLUME
tools/ctl.sh greet                   # 立刻念一句招呼台詞（測試用）
tools/ctl.sh anim 下雨的天空          # 立刻畫一段動畫（不給主題就隨機）
tools/ctl.sh schedule 20 30 8 22     # 招呼每 20 分鐘、動畫每 30 分鐘、8 點到 22 點；不給參數就顯示目前設定
tools/ctl.sh profile off             # 關掉雲端記憶（on 打開），存在裝置上，下一次對話生效
tools/ctl.sh profile refresh         # 手機改了試算表（個性或記憶）後，立刻重新讀
```

裝置找不到 `liangliang.local` 時，加 `--host <IP>`。`device.env` 的三組一直保留當備援，新增的清單存在裝置上，最多三組。

## 螢幕

左半邊是全家福，截圖裡換成「全家福 不公開」的框；右半邊是動畫與中文狀態。

| 待機 | 聆聽中 | 說話中 |
|---|---|---|
| <img src="docs/img/screens/standby.png" width="280" alt="待機：右邊放大的「亮亮」與「待機中」"> | <img src="docs/img/screens/listening.gif" width="280" alt="聆聽中：耳朵，聲波一道道傳進耳朵"> | <img src="docs/img/screens/speaking.gif" width="280" alt="說話中：嘴巴開合，聲波往外傳"> |
| **唱歌中** | **查詢中** | **連線中** |
| <img src="docs/img/screens/singing.gif" width="280" alt="唱歌中：音符上下跳動"> | <img src="docs/img/screens/searching.gif" width="280" alt="查詢中：嘴巴動畫"> | <img src="docs/img/screens/connecting.png" width="280" alt="連線中：太陽圖示"> |
| **畫動畫（gpt-5.5 編排「下雨的天空」）** | | |
| <img src="docs/img/screens/anim-rain.gif" width="280" alt="雲下面的雨絲一格一格往下落，底下有 RAIN 字樣"> | | |

動畫截圖用 `tools/screenshot.sh <輸出目錄> --anim <主題>`，請亮亮畫一段並把每一格存成 GIF。

截圖由裝置的畫面緩衝直接讀回：指令介面的 `screen.dump` 傳回最後一次送上螢幕的 1 KB 點陣，`tools/screenshot.sh <輸出目錄>` 依序切換各畫面、存成 PNG 與 GIF，再切回待機。全家福預設遮掉，加 `--keep-photo` 才保留，那種截圖不要上傳。

中文字型是 [Fusion Pixel Font](https://github.com/TakWolf/fusion-pixel-font) 12px 等寬台灣字形。`tools/scripts/make_oled_ui.py` 在編譯時只把 `rust/src/ui.rs` 字串裡用到的字轉成點陣，連同動畫一起放進韌體，字形表約 3.6 KB。

全家福用藍色通道加固定門檻轉成黑白（`--channel B --threshold 110`）。範例照片是黃色背景，黃色的藍色分量低、膚色的高，這樣臉會亮、背景會暗。換照片時可能要調門檻，參數見 `tools/scripts/make_oled_image.py`。

## 喚醒詞

模型與訓練程式都在 repo 裡：

- 模型：`rust/assets/kws/nihao_liangliang.tflite`，評估指標在同目錄的 `.json`
- 訓練：`tools/kws/`，包含合成語音、切段、從機器人麥克風錄音、訓練與量化

從機器人麥克風錄音要先在 `device.env` 設 `RECORD_PORT=1` 重新燒錄。第一版用 22 種合成聲線加 1 位家人的錄音訓練，一般語音誤喚醒約每小時 1.8 次。做法與數字見 [docs/06-wake-word-plan.md](docs/06-wake-word-plan.md)。家人的錄音放 `assets/private/kws/`，不進版控。

## 測試工具

| 工具 | 用途 |
|---|---|
| `tools/ctl.sh` | Wi-Fi 指令介面客戶端：查狀態、新增或刪除 Wi-Fi、掃描、重新開機 |
| `tools/realtime/e2e_speaker.py` | 用筆電喇叭播喚醒詞、問題和「拜拜」給亮亮聽，從序列埠 log 檢查每一輪是否完成 |
| `tools/realtime/rt_probe.py` | 在主機上模擬裝置連 Realtime，量測延遲與訊息大小 |
| `tools/realtime/web_search_probe.py` | 量測網路查詢的耗時與回應大小 |
| `tools/realtime/sing_probe.py`、`sing_compare.py` | 用文字請各模型唱歌，存下語音並估計音高起伏 |
| `tools/screenshot.sh` | 從裝置讀回螢幕畫面，存成 PNG 與 GIF，全家福預設遮掉 |
| `tools/realtime/make_clip.py` | 用 OpenAI TTS 產生提示音 |
| `tools/scripts/heapwalk_diff.py` | `HEAP_WALK=1` 時比對序列埠印出的 heap 區塊，找洩漏 |

## 目錄

| 路徑 | 內容 |
|---|---|
| `rust/` | Rust 韌體：`src/`、`build.sh`、分割表、喚醒詞元件（`components/xz_kws`）與模型、提示音 |
| `firmware/` | `instructions.txt`（模型指示）、`flash.sh`；另有舊的 C++ 韌體建置腳本與 patch |
| `tools/kws/` | 喚醒詞資料與訓練的容器和腳本 |
| `tools/cloud/` | 雲端個性與記憶的 Apps Script、測試與模擬伺服器 |
| `tools/realtime/` | Realtime 協定探測、端對端測試、提示音產生 |
| `tools/scripts/` | OLED 圖片與字形轉換、序列埠 log |
| `tools/esptool/`、`tools/imgtool/`、`tools/fontgen/` | 鎖版的工具容器 |
| `server/` | 舊架構的 bridge（見下節） |
| `docs/` | 偵察紀錄、設計與量測文件 |

## 注意事項

- 金鑰和 Wi-Fi 密碼會編進韌體，有全家福時照片點陣也在裡面。`rust/target/` 的產物不要公開散布。
- Wi-Fi 指令介面的密碼在區網內不加密傳送，請在可信任的網路使用。
- 分割表只有一個 factory 分割區（約 2.9 MB），不支援 OTA，更新韌體要接 USB。
- 板子上沒有 BOOT 鍵，只有電源開關，要開始對話只能說喚醒詞。韌體仍保留 GPIO9 按鍵的處理。
- Realtime 模型多半拒唱（`gpt-realtime-2.1` 實測 7 次只唱 1 次），所以清唱改由 `gpt-audio-1.5` 負責。有版權的流行歌，模型可能拒唱或只唱一段，旋律也不一定跟原曲相同。
- 音樂盒要加歌，在 `rust/src/music.rs` 用簡譜字串新增。

## 實測紀錄

2026-11-29 在 xmini-c3-v3 實機上的結果。量測方法與完整數字見各 docs。

### 記憶體

| 項目 | 結果 |
|---|---|
| 洩漏 | Rust std 在 ESP-IDF 上每條執行緒結束後留下約 176 bytes；每次對話建立三條，合計約 500 bytes。改成常駐執行緒後，連續 10 輪對話結束時的 free heap 在 ±150 bytes 內 |
| 對話中最低 free heap | 一般對話約 40 到 46 KB；清唱時兩條 TLS 同開約 31 KB |
| stack 依實測縮小 | 主執行緒 5.5 KB、麥克風 4.5 KB、網路 7 KB、畫面 3 KB、播放 3 KB、指令 5 KB，各留約 2 KB 餘裕 |

細節見 [docs/05](docs/05-rust-plan.md) 的「記憶體洩漏」與「清唱、招呼台詞與截圖」。

### 喚醒詞被鍵盤聲誤觸發

家人反映亮亮常常自己說「我在哦」（喚醒回應的提示音）。用合成打字聲餵給第一版模型（`tools/kws/train/noise_probe.py`，裝置同一套特徵與判定）：

| 打字聲 | 原本每小時誤觸發 | 加「連續 200 ms 有聲」檢查後 |
|---|---|---|
| 小聲（-30 dBFS） | 24 | 0 |
| 中等（-20 dBFS） | 282 | 0 |
| 大聲（-12 dBFS） | 516 | 0 |
| 大聲加 0.4 秒房間回音 | 6 | 6 |

原因是第一版的負樣本沒有敲擊聲。重新訓練的第二版加入合成的打字、敲桌子、滑鼠聲（含房間回音），門檻 240：

| 項目 | 第一版（門檻 204） | 第二版（門檻 240） |
|---|---|---|
| 合成打字聲，五種音量與回音 | 每小時 6 到 420 次 | 都是 0 |
| 一般語音誤喚醒（test 串流） | 每小時 1.8 次 | 0.45 次 |
| 真人喚醒率（test） | 94.4% | 98.6% |
| 合成聲線喚醒率（test） | 74.4% | 72.6% |
| 實機：喇叭播 60 秒大聲打字聲 | 檢查擋下 100 多次，漏 1 次（2 分鐘） | 0 次 |
| 實機：喇叭播「你好亮亮」 | | 2 輪都第一次就喚醒 |

「像不像說話」的檢查保留當保險，條件是比底噪高 4 dB、連續 150 ms。一開始用 10 dB／200 ms，模擬人離得遠（訊噪比 6 dB）時，模型已認出的 62 段只剩 3 段能喚醒；放寬後 62/62。

### 唱歌

| 模型 | 會唱嗎 |
|---|---|
| `gpt-realtime-2.1`（對話用） | 7 次只唱 1 次 |
| `gpt-audio-1.5` | 每次都唱，用來清唱 |
| `gpt-audio-mini`、`gpt-4o-mini-tts` | 用念的 |

音樂盒〈小星星〉用裝置麥克風錄音驗證，42 個音的音高與節拍都正確。

### 雲端記憶

| 項目 | 結果 |
|---|---|
| ESP32 讀一次 Apps Script | 8.6 到 10.1 秒（兩條 TLS 加 Apps Script 執行）；筆電 2 到 4.4 秒 |
| ESP32 寫入一次 | 6.6 到 6.8 秒 |
| 讀取時機 | 待機時讀、存 flash。對話中讀的話，主人的第一句話會比記憶先到，heap 也掉到 22 KB |
| 端對端 | 說「我最喜歡紫色」→ 模型自己寫進家人檔案 → 對話結束自動同步 → 下一次問「你知道我最喜歡什麼顏色嗎」→「我記得是紫色！」 |

### 畫動畫

| 項目 | 結果 |
|---|---|
| 格式 | 每個圖形是一行字串，例如 `C 64 30 12 1`（圓心 64,30、半徑 12、實心），比每個圖形一個 JSON 物件少一半 token |
| 編排時間 | 筆電呼叫 `gpt-5.5` 8 到 10 秒；ESP32 上 13 到 17 秒（含兩次 TLS）。`gpt-5.4-mini` 只要 3 到 5 秒，但圖形少一半、畫面較簡陋，所以預設用 `gpt-5.5` |
| 大小 | 一段 4 到 6 格、75 到 96 個圖形，動畫 JSON 1.1 到 1.4 KB，整個回應約 5 KB |
| 記憶體 | 對話中畫（兩條 TLS 同開）heap 最低 36.7 KB；畫面執行緒 stack 3.5 KB，最少剩 1.6 KB |

### 打斷說話

板子沒有回音消除，喇叭離麥克風只有幾公分。音量 110 時，回音傳到麥克風約 87 到 89 dB（int16 滿刻度約 90），麥克風幾乎被自己的聲音塞滿，人聲疊不上去；用「麥克風比喇叭大聲多少」來判斷時，只放回音就一直誤判。

所以只在喇叭安靜的空檔聽：最近 180 ms 都沒送聲音進喇叭，麥克風又比底噪高 15 dB、連續 120 ms，就算插話。偵測到後丟掉還沒播的語音、送 `response.cancel`、補送最近 300 ms 的錄音，再改成聆聽。

| 測試（筆電喇叭播人聲） | 結果 |
|---|---|
| 句間空檔的麥克風 | 只有回音時 38 到 39 dB，底噪 31 到 33 dB；有人說話時 48 到 58 dB |
| 只放回音（講一段長故事） | 不會誤判 |
| 講故事時播「等一下等一下，今天星期幾」 | 2 輪都停下來 |

限制：要等到下一個句間空檔才會停，主人前面講的話大多沒收到，停下來後要再說一次。旁邊有人聊天或開電視，碰到空檔也可能讓它停。

### OpenAI 模型停用盤點

依 [OpenAI 停用公告](https://developers.openai.com/api/docs/deprecations) 與 `GET /v1/models` 的 `shutdown_date`：

| 用途 | 模型 | 狀態 |
|---|---|---|
| 對話 | `gpt-realtime-2.1` | 沒有停用日；2027-01-20 停用的是舊的 `gpt-realtime`，官方替代就是 2.1 |
| 清唱、招呼 | `gpt-audio-1.5` | 沒有停用日；`gpt-audio`、`gpt-audio-mini` 2027-01-20 停用 |
| 網路查詢 | `gpt-5.5` | 沒有停用日 |
| 轉文字 | `gpt-4o-mini-transcribe` → `gpt-transcribe` | 舊的 2027-02-26 停用；新的在 Realtime 裡實測可用，5 句有 4 句輸出繁體 |
| 產生提示音（開發工具） | `gpt-4o-mini-tts` → `gpt-audio-1.5` | 舊的 2027-01-06 停用；`tools/realtime/make_clip.py` 已改用新的 |

GPT-Live（`gpt-live-1.1`，`v1/live/sessions`）是另一套 API，事件與工具處理都不同，官方沒有說它取代 Realtime，目前不遷移。

## 舊架構

本 repo 一開始沿用上游 xiaozhi 韌體，改連筆電上的自架 bridge，由 bridge 呼叫 OpenAI。之後改成 C++ 韌體直連 Realtime，最後才換成現在的 Rust 版。舊版的程式還留在 `firmware/`（C++ 韌體 patch）和 `server/`（bridge），說明見 docs/02 到 docs/04。

## 文件

| 文件 | 內容 |
|---|---|
| [docs/01-device-recon.md](docs/01-device-recon.md) | 硬體與出廠韌體偵察、配網 API、備份還原 |
| [docs/02-bridge-and-prompt.md](docs/02-bridge-and-prompt.md) | 舊架構：bridge 設定、prompt 組成、模型實測 |
| [docs/03-native-realtime-feasibility.md](docs/03-native-realtime-feasibility.md) | 不經 bridge、直連 OpenAI Realtime 的可行性評估 |
| [docs/04-native-openai.md](docs/04-native-openai.md) | C++ 版直連 Realtime 的協定驗證與實作 |
| [docs/05-rust-plan.md](docs/05-rust-plan.md) | Rust 版規劃、分關紀錄、記憶體分析 |
| [docs/06-wake-word-plan.md](docs/06-wake-word-plan.md) | 喚醒詞「你好亮亮」的資料、訓練與第一版模型 |
| [docs/07-cloud-memory.md](docs/07-cloud-memory.md) | 雲端個性與記憶：做法、記憶規則、Apps Script 安裝 |

## 上游專案與授權

- 硬體與舊版韌體：[78/xiaozhi-esp32](https://github.com/78/xiaozhi-esp32) `v2.5.2`（commit `49b4380b`），MIT License。
- 舊版 bridge：[xinnan-tech/xiaozhi-esp32-server](https://github.com/xinnan-tech/xiaozhi-esp32-server) `v0.9.8`（commit `8f2dda09`），MIT License。`server/patches/` 裡的 `helloHandle.py`、`sendAudioHandle.py`、`tts_base.py` 是上游檔案的修改版，保留其授權。
- 喚醒詞執行：[espressif/esp-tflite-micro](https://components.espressif.com/components/espressif/esp-tflite-micro) 1.4.3 與 [esphome/esp-micro-speech-features](https://components.espressif.com/components/esphome/esp-micro-speech-features) 1.2.3，Apache License 2.0，由 ESP-IDF component manager 在編譯時下載。
- 中文字型：[Fusion Pixel Font](https://github.com/TakWolf/fusion-pixel-font) 2026.11.10，SIL Open Font License 1.1。韌體裡只有轉換後的字形點陣。

本 repo 的程式、腳本、設定、模型與文件以 MIT 授權釋出，見 [LICENSE](LICENSE)。
