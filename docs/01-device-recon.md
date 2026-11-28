# 裝置偵察結果

日期：2026-11-28。全部為唯讀操作，沒有寫入裝置 flash。

## 硬體

| 項目 | 值 | 來源 |
|---|---|---|
| 晶片 | ESP32-C3 (QFN32) revision v0.4，單核 160 MHz | `esptool flash-id` |
| Flash | 內建 4 MB（XMC，Manufacturer `0x46`，Device `0x4016`） | `esptool flash-id` |
| USB | 晶片內建 USB-Serial/JTAG，`303a:1001`，主機端 `/dev/ttyACM0` | `lsusb`、`esptool` |
| STA MAC | `9c:96:d5:xx:xx:xx`（完整值見本機 `device.env`） | `esptool`、開機 log |
| softAP MAC | `9c:96:d5:xx:xx:xx` | 開機 log |
| 音訊 codec | ES8311 | 開機 log `Es8311AudioCodec initialized` |
| 螢幕 | SSD1306 OLED | 開機 log `Install SSD1306 driver` |

## 出廠韌體

| 項目 | 值 |
|---|---|
| Project name | `xiaozhi` |
| App version | `2.3.0` |
| ESP-IDF | `v5.5.4-dirty` |
| Compile time | `Oct 28 2026 14:45:06` |
| Board SKU | `xmini-c3-v3` |

來源：開機 log 的 `app_init` 與 `Board:` 行。

出廠韌體就是開源專案 [78/xiaozhi-esp32](https://github.com/78/xiaozhi-esp32) 的編譯版。對應的板子定義在上游 `main/boards/xmini/c3-v3/`，硬體開源頁為 <https://oshwhub.com/tenclass01/xmini_c3>（見該目錄 `README.md`）。

## 備份

`backup/factory-esp32c3-<MAC>.bin`，4,194,304 bytes，SHA256：

```
eb19203cf0c44038d3196f981c5a0f46a091aff19c0964a59afc4c542e1b026e
```

備份含廠商程式與 NVS，不進版控。還原指令：

```bash
esptool -p /dev/ttyACM0 -b 460800 write-flash 0x0 backup/factory-esp32c3-<MAC>.bin
```

## 配網模式

NVS 裡沒有存過 Wi-Fi（開機 log：`NVS namespace wifi doesn't exist`），所以開機後直接進配網模式：

- 熱點 SSID `Xiaozhi-XXXX`，開放網路，無密碼。
- 裝置 IP `192.168.4.1`，DHCP 發給主機 `192.168.4.2`。
- 網頁大小 83,071 bytes。

配網頁的 HTTP API（從頁面 JavaScript 擷取）：

| 方法 | 路徑 | 內容 |
|---|---|---|
| GET | `/scan` | 附近 AP 清單，例：`{"support_5g":false,"aps":[{"ssid":" asus-1066f","rssi":-47,"authmode":3},...]}` |
| POST | `/submit` | `{"ssid": "...", "password": "..."}` |
| GET | `/advanced/config` | 出廠版回 `{"max_tx_power":0,"remember_bssid":false,"sleep_mode":false,"show_ota_config":false,"show_sleep_config":false}` |
| POST | `/advanced/submit` | `{"ota_url","max_tx_power","remember_bssid","sleep_mode"}` |
| GET | `/saved/list`、`/saved/delete?index=`、`/saved/set_default?index=` | 已存 Wi-Fi 管理 |
| GET/POST | `/voice/config`、`/voice/submit` | 語音設定 |

出廠 2.3.0 的 `show_ota_config` 是 `false`，網頁不顯示 OTA URL 欄位。上游 v2.5.2 在 `main/boards/common/wifi_board.cc:59` 設為 `true`。

目標路由器的 SSID 是 `" asus-1066f"`，開頭有一個空白字元。手動輸入時要保留這個空白。
