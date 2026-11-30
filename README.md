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
| 螢幕 | 128×64 單色 OLED。左邊全家福，右邊中文狀態；聆聽時有耳朵動畫，說話時有嘴巴動畫。開機連上 Wi-Fi、連線中與出錯時整頁顯示 AP、訊號、IP 與 MAC，出錯時多一行原因 |
| 畫動畫 | 說「畫一隻跳舞的貓」，`gpt-5.5` 用線、矩形、圓、橢圓、三角形、點、英數字當場編排 8 到 12 格的小故事，ESP32 邊收邊畫在全螢幕，約 7 秒後出現第一格。說「沒看到」會立刻重播；待機時每 30 分鐘也會隨機畫一段（見[動態繪圖](#動態繪圖)） |
| 打斷說話 | 亮亮說話時主人開口，它會在下一個句間空檔停下來改聽主人說（見下方「實測紀錄」） |
| 提示音與招呼 | 開機歡迎音、喚醒回應。待機 20 分鐘沒人說話會主動招呼（台灣時間 8 點到 21 點），台詞依 `firmware/idle_lines.txt` 的 10 句輪流，由 `gpt-audio-1.5` 念出；連不上網路時播內建的「有人在嗎～我是亮亮」。間隔與時段可用 `tools/ctl.sh schedule` 改 |
| Wi-Fi | `device.env` 最多三組，另可從筆電用指令介面新增三組，開機時連訊號最強的一組 |
| 個性 | 基本個性在 `firmware/soul.md`（天真活潑、好奇、愛問為什麼），編進韌體；開雲端記憶時，試算表 `soul` 分頁 A1 的個性接在後面並優先 |
| 雲端記憶 | 家人檔案與亮亮的筆記存在家人自己的 Google 試算表，經 Apps Script 讀寫。待機時讀進 flash，對話開始時帶入；主人說出喜好、生日等，模型自己記下，滿了會自己整理舊的。可用 `tools/ctl.sh profile on/off` 開關（見 [docs/07](docs/07-cloud-memory.md)） |
| 指令介面 | TCP 9001 一行一個 JSON，mDNS 名稱 `liangliang.local`，查狀態與管理 Wi-Fi |
| 轉達四足機器人 | 主人說「叫四足機器人往前走」，模型呼叫 `quad_control`，亮亮經 Wi-Fi 把指令送給同網段的 [4quad_robot](https://github.com/wicanr2/4quad_robot)（見 [docs/08](docs/08-quad-relay.md)） |

## 架構

<p align="center"><img src="docs/img/rust-architecture.svg" width="100%" alt="亮亮 Rust 韌體模組與資訊流：麥克風經重取樣進喚醒詞模型，觸發後對話流程經 WebSocket 連 OpenAI Realtime，下行語音由播放執行緒寫進音訊驅動；網路查詢、畫面、Wi-Fi 指令介面與錄音埠各自常駐，每個模組標出所在執行緒與 stack"></p>

金鑰和 Wi-Fi 帳密在編譯時從 `device.env` 寫進韌體。裝置開機後只需要 Wi-Fi，USB 只在燒錄和看 log 時用到，平常可以改用充電頭或行動電源供電。

韌體分成幾條執行緒，都在開機時建立。Rust std 在 ESP-IDF 上每條執行緒結束後會留下約 176 bytes，所以對話中不建立新執行緒：

| 執行緒 | 工作 |
|---|---|
| 控制（主執行緒） | 待機、觸發、對話流程與狀態切換 |
| 麥克風 | 每 60 ms 讀一次。待機時做喚醒詞偵測，對話聆聽中上傳語音 |
| 播放 | 把提示音、下行語音與清唱寫進 I2S |
| 畫面 | 切換畫面，聆聽與說話時每 220 ms 換一張動畫 |
| 網路 | 網路查詢（Responses API）、gpt-audio（清唱、招呼台詞）、動畫編排與雲端記憶讀寫，結果回填給 Realtime |
| 按鍵 | 偵測 BOOT 鍵，按一下開始對話 |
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

合併映像是完整的 4 MB，NVS 與 assets 分區都是空白，燒錄後裝置上存的設定會清掉：用指令介面加的 Wi-Fi、`schedule`、`profile on/off`，以及雲端記憶的快取。編進韌體的 `device.env` 設定不受影響，雲端記憶開機時會重新讀回。

### 5. 對話

開機時會播歡迎音，接著連 Wi-Fi，畫面出現全家福就是待機了。開機後前 3 秒喚醒詞還在暖機，不會觸發。

說「你好亮亮」，聽到回應後就可以發問。15 秒沒人說話，或跟它說「拜拜」，就會回到待機。

看序列埠 log（不重置裝置）：

```bash
docker run --rm -it --name xz5cm-serial --device /dev/ttyACM0 --group-add dialout --user $(id -u):$(id -g) \
  --memory 256m --cpus 1 --pids-limit 32 --log-opt max-size=10m --log-opt max-file=3 \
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
tools/ctl.sh anim-file 動畫.json      # 播一段存下來的動畫 JSON，不呼叫模型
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
| **唱歌中** | **查詢中** | |
| <img src="docs/img/screens/singing.gif" width="280" alt="唱歌中：音符上下跳動"> | <img src="docs/img/screens/searching.gif" width="280" alt="查詢中：嘴巴動畫"> | |
| **畫動畫（gpt-5.5 編排「下雨的天空」）** | | |
| <img src="docs/img/screens/anim-rain.gif" width="280" alt="雲下面的雨絲一格一格往下落，底下有 RAIN 字樣"> | | |

開機連上 Wi-Fi 時（停 5 秒）、按下後連線中、出錯時（停 10 秒），畫面改成整頁網路資訊：第一行是狀態與訊號強度，接著是 AP 名稱、IP 與 MAC。出錯時在第二行多一行原因，例如 `connect timeout, ws closed` 或 `Wi-Fi lost`，沒接 USB 看不到 log 時也知道卡在哪裡。`tools/screenshot.sh` 截這兩個畫面時，會把 AP、IP、MAC 換成示意值。

動畫截圖用 `tools/screenshot.sh <輸出目錄> --anim <主題>`，請亮亮畫一段並把每一格存成 GIF。

截圖由裝置的畫面緩衝直接讀回：指令介面的 `screen.dump` 傳回最後一次送上螢幕的 1 KB 點陣，`tools/screenshot.sh <輸出目錄>` 依序切換各畫面、存成 PNG 與 GIF，再切回待機。全家福預設遮掉，加 `--keep-photo` 才保留，那種截圖不要上傳。

中文字型是 [Fusion Pixel Font](https://github.com/TakWolf/fusion-pixel-font) 12px 等寬台灣字形。`tools/scripts/make_oled_ui.py` 在編譯時只把 `rust/src/ui.rs` 字串裡用到的字轉成點陣，連同動畫一起放進韌體，字形表約 4.2 KB（140 字）。

全家福用藍色通道加固定門檻轉成黑白（`--channel B --threshold 110`）。範例照片是黃色背景，黃色的藍色分量低、膚色的高，這樣臉會亮、背景會暗。換照片時可能要調門檻，參數見 `tools/scripts/make_oled_image.py`。

## 動態繪圖

說「畫一隻跳舞的貓」，亮亮會在螢幕上一格一格畫出一段 8 到 12 格的小動畫。動畫不是事先做好的，每次都由 LLM 當場編排。

### 分工

LLM 擅長想「畫面裡有什麼、接下來怎麼動」，但叫它直接輸出點陣不可行：128×64 一格就是 8,192 個點，10 格是 8 萬多個 0 與 1，又長又畫不準。所以讓 LLM 寫繪圖指令，像用程式畫畫；ESP32 只會七種基本圖形，照著指令畫出來。

| | LLM（`gpt-5.5`） | ESP32 |
|---|---|---|
| 負責 | 想故事、構圖，決定每一格放哪些圖形、怎麼移動 | 解析指令、檢查範圍、畫進畫面緩衝、控制播放速度 |
| 拿到什麼 | 繪圖規則與主題 | 每一格的指令 |
| 交出什麼 | 一段 JSON：標題、每格毫秒數、播放次數、每一格的指令 | OLED 上的動畫 |

<p align="center"><img src="docs/img/rust-drawing.svg" width="100%" alt="動態繪圖的通訊時序：主人要求畫圖，Realtime 模型呼叫 draw_animation，網路執行緒請 gpt-5.5 串流編排，每收完一格就交給畫面執行緒畫在 OLED，收完後完整播放並回填結果；說沒看到時直接重播上一段"></p>

對話用的 Realtime 模型只負責判斷「主人想看畫」，呼叫 `draw_animation` 工具並帶上主題。真正編排動畫的是另一個模型 `gpt-5.5`，由 ESP32 的網路執行緒另開一條連線呼叫 Responses API。拆開的原因：

- Realtime 模型要即時講話，把幾千字的繪圖指令塞進它的回覆會拖慢對話。
- `gpt-5.5` 構圖比較穩定，待機時的隨機動畫也能用同一套流程，不必先開對話。

### 給 LLM 的規則

規則寫在 `rust/src/anim.rs` 的 `INSTR`，每次請求都帶上，要點如下：

- 畫面 128×64 單色，原點在左上角，x 是 0 到 127，y 是 0 到 63。
- 畫成有開始、經過、結尾的小故事，8 到 12 格，每格 4 到 20 個圖形，每一格都畫完整畫面。
- 相鄰兩格動作連貫、變化明顯；主體佔畫面一半以上。
- 圖形不能旋轉，物體只做移動、放大縮小或局部變化。沒有這條時，模型會用三角形硬拼出傾斜的火箭，畫面糊成一團。
- 先寫標題與速度，再寫各格。這樣第一格寫完時，ESP32 已經知道每格要停多久。

每個圖形是一行字串，欄位用空白分隔，最後的 `f` 是 1 實心、0 空心：

| 指令 | 圖形 | 參數 |
|---|---|---|
| `L` | 線 | x1 y1 x2 y2 |
| `R` | 矩形 | x y 寬 高 f |
| `C` | 圓 | 圓心 x、y，半徑，f |
| `E` | 橢圓 | 圓心 x、y，x 半徑，y 半徑，f |
| `T` | 三角形 | 三個頂點，f |
| `P` | 點 | x y |
| `S` | 文字 | x y 英數字（6×10 字型） |

請求同時帶上 JSON schema 並設 `strict: true`（Structured Outputs），回應一定是這個格式，ESP32 不必處理亂掉的 JSON：

```json
{"title": "字串", "ms": 整數, "loops": 整數, "frames": [["指令", "指令", ...], ...]}
```

一個圖形用一行字串，不用 `{"op":"circle","x":64,...}` 這種物件。實測同樣的動畫 token 少一半，筆電上從 10 到 16 秒縮短成 8 到 10 秒。

### 範例

下面是 `gpt-5.5` 為「會飛的火箭」編排的前兩格，完整 10 格在 [`docs/examples/anim-rocket.json`](docs/examples/anim-rocket.json)：

```json
{
  "title": "會飛的火箭",
  "ms": 350,
  "loops": 2,
  "frames": [
    ["S 6 4 3", "C 14 52 2 1", "C 38 50 1 1", "P 60 8", "P 95 12", "P 115 28",
     "R 44 34 38 14 0", "T 82 34 82 48 96 41 0", "T 44 34 44 48 32 41 0", "C 63 41 5 0",
     "T 52 34 45 25 59 34 0", "T 74 34 81 25 67 34 0", "R 54 48 7 8 1", "R 65 48 7 8 1", "E 63 58 10 5 0"],
    ["S 6 4 2", "C 14 52 2 1", "C 38 50 1 1", "P 60 8", "P 95 12", "P 115 28",
     "R 44 30 38 14 0", "T 82 30 82 44 96 37 0", "T 44 30 44 44 32 37 0", "C 63 37 5 0",
     "T 52 30 45 21 59 30 0", "T 74 30 81 21 67 30 0", "R 54 44 7 8 1", "R 65 44 7 8 1", "E 63 57 8 4 1", "E 63 61 13 3 0"],
    ...
  ]
}
```

從第一格到第二格：左上角倒數從 `3` 變 `2`；機身、機翼、窗戶的 y 都減 4，火箭往上移 4 個像素；底下的火焰從空心橢圓變成實心，另外多一圈。星星（`C`、`P`）位置不變，當背景。

ESP32 照這段 JSON 畫出來的樣子（`tools/screenshot.sh <輸出目錄> --anim-file docs/examples/anim-rocket.json` 從裝置畫面緩衝截下）：

<p align="center"><img src="docs/img/screens/anim-rocket.gif" width="420" alt="會飛的火箭：倒數 3、2、1，火焰變大，火箭往上飛，越飛越小，最後出現 BYE 與 FLY"></p>

### 邊收邊畫

一段 10 到 12 格的動畫，`gpt-5.5` 在 ESP32 上要寫約 25 秒，全部收完才播的話要乾等太久。所以請求設 `stream: true`，邊收邊畫：

1. Responses API 用 SSE 一小段一小段送出 `response.output_text.delta`，網路執行緒把文字接起來。
2. `FrameScanner` 在接起來的文字裡找 `"frames":[` 之後已經寫完的 `[...]`。判斷時略過字串裡的 `]` 與跳脫字元。
3. 每找到一格，就解析成圖形，加進和畫面執行緒共用的動畫（`Arc<Mutex<Live>>`）。第一格到時呼叫 `Ui::play_live`。
4. 畫面執行緒收到一格就畫一格。下一格還沒寫好，就停在目前這格，看起來像一筆一筆畫出來。
5. 收完後，用完整的 JSON 重新解析一次，對齊邊收邊解析的結果，再用正常速度從頭播 `loops` 次，最多 30 秒。這段 JSON 也存起來，給重播用。
6. 網路執行緒把 `{ok, title, frames, seconds}` 回填給 Realtime 模型，它再說一句畫了什麼。

實測（ESP32，「會飛的火箭」）：

| 項目 | 數值 |
|---|---|
| 第一格出現 | 工作開始後約 7.6 秒（含建立 TLS 約 5 秒） |
| 之後每一格 | 約 1.8 秒 |
| 全部收完 | 24 到 25 秒，10 到 12 格、161 到 175 個圖形 |
| 動畫 JSON | 2.2 到 2.8 KB |
| 待機時畫，heap 最低 | 39 KB |
| 畫面執行緒 stack | 3.5 KB，最少剩 1.4 KB |

畫的期間，網路執行緒忙碌就不算閒置，對話不會因為 15 秒沒聲音而結束。

### ESP32 端的檢查

LLM 寫的指令不一定都合理，ESP32 會先檢查再畫：

| 項目 | 限制 |
|---|---|
| 格數、圖形數 | 最多 16 格，每格最多 32 個圖形 |
| 座標 | 裁到 -256 到 512；超出畫面的部分不畫 |
| 文字 | 只留 ASCII，最多 21 字 |
| 速度 | 每格 80 到 800 ms；收完後的完整播放最多 30 秒 |
| 看不懂的指令 | 略過該圖形，其他照畫 |

畫面執行緒用 [embedded-graphics](https://github.com/embedded-graphics/embedded-graphics) 把圖形畫進 1 KB 的畫面緩衝，再經 I2C 送到 SSD1306。播放期間收到的狀態切換（例如「說話中」）先記下，播完再顯示。

### 重播與待機動畫

- 主人說「沒看到，再給我看一次」：模型呼叫 `draw_animation` 並帶 `replay: true`。ESP32 拿存下來的 JSON 重新解析後立刻播，不連網，也不用再等。
- 待機時，每 30 分鐘（在招呼時段內）從 28 個主題隨機挑一個畫，間隔可用 `tools/ctl.sh schedule` 改。

### 自己試

```bash
tools/ctl.sh anim 下雨的天空                          # 請 gpt-5.5 畫一段（不給主題就隨機）
tools/ctl.sh anim-file docs/examples/anim-rocket.json  # 直接播一段存下來的 JSON，不呼叫模型
tools/screenshot.sh shots --anim 跳舞的貓              # 畫一段，並把每一格截成 GIF
```

自己寫 JSON 也可以，格式同上，送進去就會照著畫。

## 喚醒詞

模型與訓練程式都在 repo 裡：

- 模型：`rust/assets/kws/nihao_liangliang.tflite`，評估指標在同目錄的 `.json`
- 訓練：`tools/kws/`，包含合成語音、切段、從機器人麥克風錄音、訓練與量化

從機器人麥克風錄音要先在 `device.env` 設 `RECORD_PORT=1` 重新燒錄。第一版用 22 種合成聲線加 1 位家人的錄音訓練，一般語音誤喚醒約每小時 1.8 次。做法與數字見 [docs/06-wake-word-plan.md](docs/06-wake-word-plan.md)。家人的錄音放 `assets/private/kws/`，不進版控。

## 測試工具

| 工具 | 用途 |
|---|---|
| `tools/ctl.sh` | 指令介面客戶端：查狀態、管理 Wi-Fi、調音量與排程、播動畫、切換雲端記憶，完整指令見 `tools/ctl.py` 開頭 |
| `tools/realtime/e2e_speaker.py` | 用筆電喇叭播喚醒詞、問題和「拜拜」給亮亮聽，從序列埠 log 檢查每一輪是否完成 |
| `tools/realtime/rt_probe.py` | 在主機上模擬裝置連 Realtime，量測延遲與訊息大小 |
| `tools/realtime/web_search_probe.py` | 量測網路查詢的耗時與回應大小 |
| `tools/realtime/sing_probe.py`、`sing_compare.py` | 用文字請各模型唱歌，存下語音並估計音高起伏 |
| `tools/screenshot.sh` | 從裝置讀回螢幕畫面，存成 PNG 與 GIF，全家福預設遮掉 |
| `tools/realtime/make_clip.py` | 用 gpt-audio-1.5 照稿念，產生提示音 |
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
| stack 依實測縮小 | 主執行緒 5.5 KB、麥克風 4.5 KB、網路 7 KB、畫面 3.5 KB、播放 3 KB、指令 5 KB，各留約 2 KB 餘裕 |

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
| 模型 | `gpt-5.4-mini` 只要 3 到 5 秒，但圖形少一半、貓只剩一團實心形狀，所以用 `gpt-5.5` |
| 3 到 6 格（第一版） | ESP32 上 13 到 17 秒收完才播；對話中畫（兩條 TLS 同開）heap 最低 36.7 KB |
| 8 到 12 格，串流邊收邊畫 | 第一格約 7.6 秒出現，之後約 1.8 秒一格，24 到 25 秒收完；動畫 JSON 2.2 到 2.8 KB |
| 重播 | 主人說沒看到時，模型帶 `replay: true`，不連網立刻播 |

做法見[動態繪圖](#動態繪圖)。

### 打斷說話

板子沒有回音消除，喇叭離麥克風只有幾公分。音量 110 時，回音傳到麥克風約 87 到 89 dB（int16 滿刻度約 90），麥克風幾乎被自己的聲音塞滿，人聲疊不上去；用「麥克風比喇叭大聲多少」來判斷時，只放回音就一直誤判。

所以只在喇叭安靜的空檔聽：最近 180 ms 都沒送聲音進喇叭，麥克風又比底噪高 15 dB、連續 180 ms，就算插話。偵測到後丟掉還沒播的語音、送 `response.cancel`、補送最近 300 ms 的錄音，再改成聆聽。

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
