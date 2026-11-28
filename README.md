# xiaozhi-5cm

一台 5 公分大小的 ESP32-C3 語音機器人，原本跑開源的 [xiaozhi](https://xiaozhi.dev/zh-tw/) 韌體，預設連廠商伺服器。這個 repo 把它改成連家裡筆電上的自架伺服器（下稱 bridge），由 bridge 去呼叫 OpenAI：語音轉文字用 `gpt-4o-mini-transcribe`，對話用 `gpt-6.2-sol`，再用 Edge TTS 念出繁體中文回答。螢幕介面改成繁體中文，待命時顯示全家福相框。

裝置只負責收音、播音和顯示，辨識、對話、合成都在 bridge 上做。所以換模型或改 prompt 只要改 bridge 設定，不必重燒韌體。

## 架構

<p align="center"><img src="docs/img/architecture.svg" width="100%" alt="元件架構：ESP32-C3 經 Wi-Fi 連筆電 Docker 裡的 bridge，bridge 再呼叫 OpenAI 與 Edge TTS"></p>

整套系統有三個部分：

| 部分 | 跑在哪裡 | 做什麼 |
|---|---|---|
| ESP32-C3 小智 | 機器人本體 | 偵測喚醒詞、錄音、播音、顯示字幕。韌體是上游 xiaozhi-esp32 v2.5.2 加本 repo 的修改 |
| Bridge | 筆電上的 Docker 容器 `xz5cm-server` | 上游 xiaozhi-esp32-server v0.9.8。把語音切段、送去辨識、組 prompt、呼叫 LLM、合成語音 |
| 雲端服務 | OpenAI、Microsoft | 語音轉文字、LLM 對話、文字轉語音。API key 只存在 bridge |

裝置和 bridge 之間只走 Wi-Fi。USB 只在燒錄和看 log 時用到，平常拔掉、改用充電頭或電池供電也能對話，前提是筆電開著 bridge。

## 一輪對話怎麼走

<p align="center"><img src="docs/img/conversation-sequence.svg" width="100%" alt="一輪對話的時序：開機查 OTA、喚醒、語音上傳、辨識、LLM 呼叫工具、回填結果、TTS 播放"></p>

裝置開機時先問 bridge 的 OTA 介面要 WebSocket 位址，之後所有語音、字幕和工具呼叫都走這一條 WebSocket。

以「你現在連哪個 Wi-Fi？」為例，實測各段耗時如下：

| 階段 | 耗時 |
|---|---|
| 講完話到 VAD 判定結束 | 靜音 200 ms |
| OpenAI 語音轉文字 | 約 2 秒 |
| LLM 決定呼叫 `self_get_device_status` | 約 2.5 秒 |
| 裝置回傳狀態，LLM 產生回答 | 約 2 秒 |

從講完話到聽到回答大約 5 到 7 秒。最大的兩段是整段上傳的語音辨識和推理模型的思考時間。把 `OPENAI_REASONING_EFFORT` 從 `high` 調成 `low` 可以縮短後者。

## 整合方式

<p align="center"><img src="docs/img/integration.svg" width="100%" alt="整合流程：韌體由 build.sh 組裝後燒錄，bridge 由 .env 與範本產生設定後啟動，兩者以 OTA URL 接上"></p>

韌體和 bridge 各自組裝，靠一個設定接上：**韌體編譯時寫死的 OTA URL**。裝置開機就去打這個網址，bridge 回傳自己的 WebSocket 位址，兩邊就連上了。

### 韌體這一側

`firmware/build.sh` 不改上游原始碼樹，而是複製一份到 `build/fw-src/`，再套上這些修改：

| 修改 | 原因 |
|---|---|
| 分割表改用上游 `partitions/v2/4m.csv` | 上游 `xmini/c3-v3` 預設 16 MB flash，這顆是內建 4 MB。出廠韌體用的就是這個版面 |
| `CONFIG_OTA_URL` 指向 `http://<筆電 IP>:8003/xiaozhi/ota/` | 讓裝置開機就連自架 bridge，而不是廠商伺服器 |
| `CONFIG_LANGUAGE_ZH_TW` | 螢幕介面與提示音改繁體中文 |
| `firmware/patches/0001-oled-family-frame-and-icon.patch` | 待命時顯示全家福相框；預設表情換成笑臉太陽圖示 |
| OLED 圖片轉成 C 陣列 | 由 `tools/scripts/make_oled_image.py` 產生，放進板子目錄一起編譯 |

編譯和燒錄都在容器內完成：ESP-IDF v6.1 官方映像負責編譯，鎖版的 esptool 5.7.0 容器負責燒錄。

### Bridge 這一側

Bridge 用上游官方映像加裝 OpenCC，建成本地映像 `xz5cm-server:0.9.8-zhtw`（`server/Dockerfile`，第一次 `docker compose up` 會自動建置）。行為的改變都來自下列掛載：

| 掛載 | 內容 |
|---|---|
| `server/data/.config.yaml` | 由 `server/render-config.sh` 把 `.env` 代入 `config.template.yaml` 產生。上游會用它遞迴蓋過內建設定 |
| `server/patches/openai_responses.py` | 新增的 LLM provider，改走 OpenAI Responses API。`gpt-6.2-sol` 在 Chat Completions 上不能同時用工具與推理深度 |
| `server/patches/helloHandle.py` | 喚醒回覆句改繁體中文。上游寫死在程式裡，設定檔改不到 |
| `server/patches/zhtw.py`、`sendAudioHandle.py`、`tts_base.py` | 送往裝置的字幕與送進 TTS 的文字，含簡體時用 OpenCC `s2twp` 轉成台灣繁體。上游寫死的簡體句子與 LLM 偶爾吐出的簡體都會轉 |

Prompt 的組成方式（上游外框範本、身分 prompt、即時資訊三層）、工具清單、各模型的實測限制，詳見 [docs/02-bridge-and-prompt.md](docs/02-bridge-and-prompt.md)。

## 使用步驟

需求：Linux、Docker、NetworkManager（`nmcli`）、`jq`、`git`。

### 1. 設定金鑰

```bash
cp server/.env.example server/.env
chmod 600 server/.env
# 編輯 server/.env：OPENAI_API_KEY、WIFI_SSID、WIFI_PASSWORD
```

| 變數 | 用途 |
|---|---|
| `LLM` | `ChatGPTResponsesLLM`（預設，可設推理深度）、`ChatGPTLLM`（Chat Completions）或 `DeepSeekLLM` |
| `OPENAI_MODEL` | 預設 `gpt-6.2-sol` |
| `OPENAI_REASONING_EFFORT` | `low`、`medium`、`high`、`xhigh`，只在 `ChatGPTResponsesLLM` 生效 |
| `TTS` | `EdgeTTS`（免金鑰）或 `OpenAITTS` |

### 2. 啟動 bridge

```bash
server/render-config.sh
docker compose -f server/docker-compose.yml up -d
curl http://<筆電 IP>:8003/xiaozhi/ota/
# 應回：OTA接口运行正常，向设备发送的websocket地址是：ws://<筆電 IP>:8000/xiaozhi/v1/
```

### 3. 備份出廠韌體

第一次燒錄前一定要做：

```bash
tools/build-esptool-image.sh
mkdir -p backup
docker run --rm --device /dev/ttyACM0 --group-add dialout --user $(id -u):$(id -g) \
  -v "$PWD/backup":/work/backup xz5cm-esptool:5.7.0 \
  esptool -p /dev/ttyACM0 -b 921600 read-flash 0 ALL backup/factory.bin
```

### 4. 編譯與燒錄

```bash
# 選用：放一張照片當待命相框，沒有就只換圖示
cp ~/path/to/family.png assets/private/family.png

firmware/build.sh      # 可帶參數改 OTA URL，預設用 wlp9s0f0 的 IP
firmware/flash.sh
```

### 5. 配網

燒錄會覆寫 NVS，裝置開機後會進配網模式，開出熱點 `Xiaozhi-XXXX`。可以用手機連熱點後開 `http://192.168.4.1` 設定，或在主機上執行：

```bash
tools/provision-wifi.sh Xiaozhi-XXXX
```

腳本會比對裝置掃描到的 SSID，所以路由器名稱前後帶空白也能選對。

### 6. 對話

說「你好小智」，或按一下按鍵。用 `docker logs -f xz5cm-server` 可以看到辨識文字、LLM 回覆與工具呼叫。

## 螢幕相框與圖示

螢幕是 128×64 的單色 OLED。韌體 patch 加了兩個畫面：

- 待命相框：狀態變成「待命」時，全螢幕顯示 64×64 的照片，右側提示「說 你好小智 叫我」。一喚醒就收起。
- 笑臉太陽圖示：取代上游預設的機器人符號，出現在中性表情時。

照片轉換用藍色通道加固定門檻（`--channel B --threshold 110`）。原因是 SSD1306 把 LVGL 的暗色點亮、亮色熄滅，而範例照片是黃色背景：黃色的藍色分量低、膚色的高，用藍色通道才能讓臉亮、背景暗。換別張照片時可能要調門檻，參數說明見 `tools/scripts/make_oled_image.py`。

`assets/private/` 已列入 `.gitignore`，照片和由它產生的 C 檔都不會進版控。燒好的韌體含照片點陣，不要公開散布 `build/` 的產物。

## 目錄

| 路徑 | 內容 |
|---|---|
| `firmware/` | `build.sh`、`flash.sh` 與韌體 patch |
| `server/` | bridge 的 compose 檔、設定範本、`.env` 範例、對上游的掛載檔 |
| `tools/provision-wifi.sh` | 經裝置熱點送 Wi-Fi 帳密 |
| `tools/scripts/` | OLED 圖片轉換、圖示繪製、序列埠 log、分割表檢視 |
| `tools/diagrams/` | 產生 `docs/img/` 時序圖與整合圖的腳本 |
| `tools/esptool/`、`tools/imgtool/` | 鎖版的工具容器 |
| `assets/oled/` | 太陽圖示原檔 |
| `docs/` | 偵察紀錄、bridge 與 prompt 說明、直連 OpenAI 評估 |

## 注意事項

- 筆電 IP 由 DHCP 配發。IP 變了裝置就找不到 bridge，建議在路由器設 DHCP 保留，或重編韌體帶新 OTA URL。
- 4 MB 版面只有一個 factory 分割區，不支援 OTA 線上更新韌體，更新要接 USB 燒錄。
- 開機 log 會出現 `gpio: conflict found for GPIO[12]`。上游把 GPIO12 用在電池偵測，它也是 SPI flash 的 HD 腳；flash 跑 DIO 模式用不到 HD，裝置運作正常。
- 配網熱點沒有密碼，請在可信任的環境操作。
- 上游 prompt 外框 `agent-base-prompt.txt` 含一段 `<safety_compliance>` 政治立場聲明，本 repo 目前沒有覆寫它，說明見 docs/02。

## 文件

| 文件 | 內容 |
|---|---|
| [docs/01-device-recon.md](docs/01-device-recon.md) | 硬體與出廠韌體偵察、配網 API、備份還原 |
| [docs/02-bridge-and-prompt.md](docs/02-bridge-and-prompt.md) | Bridge 設定、prompt 三層組成、工具、模型實測、對上游的修改 |
| [docs/03-native-realtime-feasibility.md](docs/03-native-realtime-feasibility.md) | 讓 ESP32-C3 不經 bridge、直連 OpenAI Realtime 的可行性評估 |

## 上游專案與授權

- 韌體：[78/xiaozhi-esp32](https://github.com/78/xiaozhi-esp32) `v2.5.2`（commit `49b4380b`），MIT License。
- Bridge：[xinnan-tech/xiaozhi-esp32-server](https://github.com/xinnan-tech/xiaozhi-esp32-server) `v0.9.8`（commit `8f2dda09`），MIT License。`server/patches/` 裡的 `helloHandle.py`、`sendAudioHandle.py`、`tts_base.py` 是上游檔案的修改版，保留其授權。

本 repo 的腳本、設定、patch 與文件以 MIT 授權釋出，見 [LICENSE](LICENSE)。
