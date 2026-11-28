# xiaozhi-5cm

讓一台 ESP32-C3 小型語音機器人（xmini-c3-v3 板，跑 [xiaozhi](https://xiaozhi.dev/zh-tw/) 開源韌體）連上自家 Wi-Fi，改用自架 bridge 和 OpenAI ChatGPT 對話，也保留切換 DeepSeek 的設定。

```
 ESP32-C3 機器人                 本機 Docker: xiaozhi-esp32-server            雲端
┌──────────────┐  HTTP :8003   ┌──────────────────────────────┐
│ xiaozhi      │──── OTA ─────▶│ OTA 介面：回傳 WebSocket 位址 │
│ v2.5.2       │               │                              │   OpenAI ASR
│ ES8311 音訊  │  WS :8000     │ VAD → ASR → LLM → TTS        │──▶ ChatGPT / DeepSeek
│ SSD1306 OLED │◀── Opus ─────▶│                              │   Edge TTS
└──────────────┘               └──────────────────────────────┘
```

裝置只負責收音、播音和顯示。語音辨識、對話和語音合成都在 bridge 上做，所以換模型只要改 bridge 設定，不用重燒韌體。

## 硬體

| 項目 | 值 |
|---|---|
| 晶片 | ESP32-C3 (QFN32) rev v0.4，內建 4 MB flash |
| USB | 晶片內建 USB-Serial/JTAG，Linux 上是 `/dev/ttyACM0` |
| 音訊 | ES8311 codec |
| 螢幕 | SSD1306 OLED |
| 板子 SKU | `xmini-c3-v3`，硬體開源頁 <https://oshwhub.com/tenclass01/xmini_c3> |

偵察過程與出廠韌體資訊見 [docs/01-device-recon.md](docs/01-device-recon.md)。

## 目錄

| 路徑 | 內容 |
|---|---|
| `firmware/build.sh` | 在 ESP-IDF v6.1 容器內編譯上游 xiaozhi-esp32 v2.5.2，套用 4 MB flash 版面並寫入 OTA URL |
| `firmware/flash.sh` | 在容器內用 esptool 燒錄 |
| `server/` | bridge：xiaozhi-esp32-server v0.9.8 的 compose 檔、設定範本、`.env` 範例 |
| `tools/provision-wifi.sh` | 主機暫連裝置熱點，透過配網 API 送出 Wi-Fi 帳密 |
| `tools/esptool/` | 鎖版的 esptool 5.7.0 容器 |
| `docs/` | 偵察結果、bridge 設計與驗證紀錄 |

## 使用步驟

需求：Linux、Docker、NetworkManager（`nmcli`）、`jq`。所有建置與燒錄都在容器內執行。

### 1. 設定金鑰

```bash
cp server/.env.example server/.env
chmod 600 server/.env
# 編輯 server/.env：OPENAI_API_KEY、WIFI_SSID、WIFI_PASSWORD
```

`LLM=ChatGPTLLM` 用 OpenAI，`LLM=DeepSeekLLM` 用 DeepSeek（要填 `DEEPSEEK_API_KEY`）。

### 2. 啟動 bridge

```bash
server/render-config.sh          # 由 .env 產生 server/data/.config.yaml
docker compose -f server/docker-compose.yml up -d
curl http://<本機 IP>:8003/xiaozhi/ota/
# 應回：OTA接口运行正常，向设备发送的websocket地址是：ws://<本機 IP>:8000/xiaozhi/v1/
```

### 3. 編譯與燒錄韌體

先備份出廠 flash，這一步不可省略：

```bash
tools/build-esptool-image.sh
mkdir -p backup
docker run --rm --device /dev/ttyACM0 --group-add dialout --user $(id -u):$(id -g) \
  -v "$PWD/backup":/work/backup xz5cm-esptool:5.7.0 \
  esptool -p /dev/ttyACM0 -b 921600 read-flash 0 ALL backup/factory.bin
```

再編譯與燒錄：

```bash
firmware/build.sh                         # OTA URL 預設 http://<wlp9s0f0 IP>:8003/xiaozhi/ota/
firmware/flash.sh
```

`build.sh` 可以帶參數指定別的 OTA URL。

### 4. 配網

裝置開機後沒有已存的 Wi-Fi，會開熱點 `Xiaozhi-XXXX`，位址是 `192.168.4.1`。手機連上熱點後用瀏覽器填 Wi-Fi，或在主機執行：

```bash
tools/provision-wifi.sh Xiaozhi-XXXX
```

腳本會比對裝置掃描到的 SSID。路由器 SSID 前後帶空白時，也能選到正確的那一個。

### 5. 對話

說「你好小智」或按一下按鍵就能開始對話。用 `docker logs -f xz5cm-server` 可以看 ASR、LLM、TTS 每一段的輸出。

## 注意事項

- 上游 `xmini/c3-v3` 預設 16 MB flash。這顆是 4 MB，所以 `build.sh` 改用上游 `partitions/v2/4m.csv`，版面與出廠韌體相同。這個版面只有一個 factory 分割區，不支援 OTA 線上更新韌體。
- 本機 IP 由 DHCP 配發。IP 變了，裝置就找不到 bridge，建議在路由器設 DHCP 保留。
- 開機 log 有 `gpio: conflict found for GPIO[12]`。上游把 GPIO12 用在電池偵測，它同時也是 SPI flash 的 HD 腳。flash 跑 DIO 模式用不到 HD 腳，所以裝置運作正常。
- 配網熱點沒有密碼，請在可信任的環境操作。

## 上游專案與授權

- 韌體：[78/xiaozhi-esp32](https://github.com/78/xiaozhi-esp32) `v2.5.2`（commit `49b4380b`），MIT License。
- Bridge：[xinnan-tech/xiaozhi-esp32-server](https://github.com/xinnan-tech/xiaozhi-esp32-server) `v0.9.8`（commit `8f2dda09`），MIT License。

本 repo 只放腳本、設定與文件，不重新散布上游原始碼與出廠韌體。授權為 MIT，見 [LICENSE](LICENSE)。
