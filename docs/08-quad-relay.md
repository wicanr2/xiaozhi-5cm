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
| 實機，使用者說話 | 往前走、往前走十步（模型自己拆成 6 步加 4 步）、停下來、回原位都轉達成功；來回 181 到 1175 ms |
| 實機，筆電喇叭播合成語音（4quad_robot `tools/scripts/e2e_relay.py`） | 4 句都轉達成功；從說完到呼叫工具 4.2 到 7.2 秒，模型都是先說一句話才呼叫 |

對話中最低 free heap 為 24 到 25 KB（`esp_get_minimum_free_heap_size`，開機以來的最低值）。還沒有在同一次開機裡比較加入 quad_control 前後的差異。

## 語音佇列卡死（2026-11-30）

第一次跑端對端測試時，亮亮在說話中停住，task watchdog 每 5 秒觸發一次（`IDLE (CPU 0)` 沒餵狗，執行中的是 `websocket_task`）。`riscv32-esp-elf-addr2line` 解出當時停在：

```
std::sync::mpmc::utils::Backoff::spin_light
std::sync::mpmc::array::Channel<AudioChunk>::start_send
std::sync::mpmc::array::Channel<AudioChunk>::try_send
```

std 的有界 channel（`sync_channel`）在送出端搶到位置、接收端還沒標記空出時，`try_send` 會原地空轉等待，不讓出 CPU。C3 只有一顆核心，WebSocket task 的優先權比播放執行緒高。推測播放執行緒停在「取走資料、還沒標記空位」的那一步時，WebSocket task 開始空轉，播放執行緒再也輪不到，兩邊卡死。這段推論來自 backtrace 與 std 原始碼的位置，沒有直接觀察到兩條 task 的交錯。

修正：`rust/src/audioq.rs` 改用 Mutex 加 Condvar 的有界佇列，送出端只做上鎖、放入、通知，不會空轉，也不會阻塞（仍然避免替 C task 建立 std 的 `Thread` 物件，見 docs/05「記憶體洩漏」）。對話語音、清唱、招呼台詞三處都改用它。主機單元測試 4 項通過；修正後跑完一次 4 句的端對端測試與一次 34 秒的對話，沒有再觸發 watchdog。
