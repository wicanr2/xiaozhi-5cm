# 轉達四足機器人

亮亮可以替主人指揮同一個 Wi-Fi 裡的四足機器人（[wicanr2/4quad_robot](https://github.com/wicanr2/4quad_robot)）。主人說「叫四足機器人往前走三步」，Realtime 模型呼叫 `quad_control` 工具，亮亮把參數轉成一行 JSON，送到四足機器人的指令介面，回應原樣回填給模型，模型再用語音回覆主人。

四足機器人沒有麥克風，聲控靠亮亮轉達。

## 設定

`device.env`：

| 鍵 | 說明 |
|---|---|
| `QUAD_HOST` | 四足機器人的位址，預設 `quad.local`（四足機器人以 mDNS 廣播），也可以填 IP |
| `QUAD_TOKEN` | 四足機器人 `device.env` 的 `QUAD_CONTROL_TOKEN`。空的就不註冊工具 |

兩台要連同一個 Wi-Fi。

## 工具

`rust/src/quad.rs` 的 `definition()`：

| 參數 | 說明 |
|---|---|
| `action` | `forward`、`backward`、`turn_left`、`turn_right`、`dance`、`hello`、`wave_hand`、`push_up`、`up_down`、`moonwalk`、`hide`、`scared`、`home`、`stop`、`status` |
| `steps` | 步態週期數 1 到 6，沒給就是 2 |

轉換規則：`stop` → `{"cmd":"stop"}`，`status` → `{"cmd":"status"}`，其餘 → `{"cmd":"action","name":<action>,"steps":<steps>}`。與 4quad_robot 的模擬腳本 `tools/liangliang_sim.py` 相同，協定細節見該 repo 的 `docs/03-liangliang-relay.md`。

## 做法

| 項目 | 做法 |
|---|---|
| 連線 | 每次呼叫開一條 TCP 連線：先送 `{"cmd":"auth","token":...}`，再送指令、讀一行回應後關閉。連線逾時 2.5 秒，讀寫逾時 2 秒 |
| 位址 | `quad.local` 由 lwIP 的 mDNS 查詢解析（`LWIP_DNS_SUPPORT_MDNS_QUERIES`，ESP-IDF v6.1 預設開啟）。解析到的位址記下來重用，連線失敗才重新查 |
| 執行位置 | 在對話迴圈裡直接處理。四足機器人收到指令就回應，不等動作做完。不排進常駐網路執行緒，否則畫動畫（20 到 30 秒）時「停下來」會被延後 |
| 記憶體 | 讀取緩衝 512 bytes（`BufReader` 預設 8 KB） |
| 失敗 | 回填 `{"error":"四足機器人沒有回應，…"}`，模型照實告訴主人 |

## 驗證

| 項目 | 結果 |
|---|---|
| `quad.rs` 主機單元測試（假的四足機器人伺服器） | 3 項通過：轉換規則、來回、token 錯誤與連不上 |
| 實機 | 未測。需要亮亮接上主機燒錄，兩台連上同一個手機熱點 |

實機驗收要記錄：從主人說完到四足機器人開始動的時間、對話中最低 free heap 與加入前比較。
