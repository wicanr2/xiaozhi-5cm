# 雲端個性與記憶

ESP32-C3 的記憶體放不下長期記憶，所以亮亮的個性與記憶放在家人自己的 Google 試算表，由一支 Google Apps Script 網頁服務代為讀寫。手機打開試算表就能看、能改。

## 做法

| 項目 | 做法 |
|---|---|
| 個性 | 基本個性是 repo 的 `firmware/soul.md`（公開版，編進韌體）。雲端的完整版是試算表同一個資料夾裡的 `soul.md`（Google 文件或純文字檔，手機可編輯），接在韌體指示後面並優先；找不到 `soul.md` 才用試算表 `soul` 分頁的 A1 |
| 存放 | Google 試算表：分頁 `user`（家人檔案，一列一筆）、`memory`（亮亮的筆記，一列一筆）、`log`（每次寫入的紀錄） |
| 中介 | Google Apps Script 網頁服務（`tools/cloud/liangliang_profile.gs`）。裝置只拿網址與密碼，不在 ESP32 上處理 OAuth |
| 讀取 | 待機時由網路執行緒讀，Apps Script 回傳的原始 JSON 存進 flash 的 `assets` 分區（內容有變才寫）。對話開始時從 flash 取出，放進第一次的 `session.update`，對話中不連 Google |
| 更新時機 | 開機後、對話中寫過記憶的那次對話結束後、待機每 60 分鐘。手機改了試算表想馬上生效，執行 `tools/ctl.sh profile refresh` |
| 寫入 | 模型呼叫 `memory` 工具，參數轉給 Apps Script，結果原樣回給模型 |
| 開關 | `tools/ctl.sh profile off`／`on`，存在裝置的 NVS，重開機也記得，下一次對話生效。關掉時只用韌體內建的指示與個性，也不提供 `memory` 工具 |
| 上限 | 個性 600 字、家人檔案 600 字、筆記 900 字，由 Apps Script 檢查。中文一字 3 bytes，加上韌體內建指示，`session.update` 約 9 KB |

Google Drive 的 API key 只能讀公開檔案，寫入私人檔案要用 OAuth，所以這裡改用 Apps Script：它以試算表擁有者的身分執行，裝置只要知道網址與密碼。

## 記憶的規則

仿照 Nous Research 的 Hermes Agent（[記憶文件](https://hermes-agent.nousresearch.com/docs/user-guide/features/memory)）：

| 規則 | 內容 |
|---|---|
| 兩份記憶 | `user` 放家人的喜好、生日、習慣；`memory` 放家裡的事、約定、近況 |
| 操作 | `add` 新增；`patch` 只把 `old_text` 那一段換成 `content`，其他文字不動；`remove` 刪除含 `old_text` 的那一筆。沒有 `replace`，避免一次蓋掉同一筆裡的其他事 |
| 比對 | `old_text` 先找完全相同的一筆，再找唯一包含它的一筆；符合不只一筆就拒絕，找不到就附上最接近的幾筆 |
| 上限 | 一批操作的結果超過上限就整批拒絕，不自動刪。回傳目前條目與用量，模型要在同一批先刪掉或縮短舊的，再新增 |
| 整理 | 指示裡寫明用量超過 80% 先整理。每次對話開始時，記憶的標題帶用量，例如 `家人檔案（user） [45% — 270/600 字]` |
| 生效 | 每次對話開始時載入一份快照。對話中寫入的內容下次對話才會出現在指示裡，這次以工具回傳的為準 |
| 清理 | 去掉控制字元與分隔符號 `§`，單筆最多 200 字 |

什麼該記、什麼不記，寫在裝置組指示時附上的「記憶的用法」（`rust/src/profile.rs` 的 `GUIDE`）：主人說出喜好、生日、家人的名字、約定、重要的事時主動記，說「記住…」一定記；小事、閒聊、查得到的資訊、只跟這次對話有關的事不記。

## 安裝

1. 在 Google Drive 新增一份試算表，例如「亮亮的記憶」。
2. 選單「擴充功能」→「Apps Script」，把 `tools/cloud/liangliang_profile.gs` 的內容整份貼上，儲存。
3. 左側「專案設定」→「指令碼屬性」→ 新增屬性 `SECRET`，值是一組長一點的亂碼，例如在筆電執行 `head -c 18 /dev/urandom | base64` 產生。
4. 右上「部署」→「新增部署作業」→ 類型選「網頁應用程式」：
   - 執行身分：我
   - 誰可以存取：任何人
5. 第一次部署會要求授權存取試算表，照畫面同意。複製「網頁應用程式網址」（結尾是 `/exec`）。
6. 在 `device.env` 填入：
   ```
   PROFILE_URL=https://script.google.com/macros/s/.../exec
   PROFILE_SECRET=第 3 步的亂碼
   ```
7. 重新編譯燒錄：`rust/build.sh && firmware/flash.sh rust/target/xiaoyou-merged.bin`。
8. 在試算表同一個資料夾建立 `soul.md`（Google 文件即可），寫亮亮的個性。改完執行 `tools/ctl.sh profile refresh`，下一次對話生效。

「誰可以存取：任何人」是因為 ESP32 無法做 Google 登入。保護靠兩件事：網址本身很長、猜不到，以及每次請求都要帶 `SECRET`，對不上就拒絕。網址與密碼只放 `device.env`，不進版控。

改了 `.gs` 之後要「部署」→「管理部署作業」→ 編輯 → 版本選「新版本」，網址不變；按「新增部署作業」會產生新網址。讀 `soul.md` 需要 Drive 與文件權限：先在編輯器選 `testSoul` 執行一次，照畫面授權，記錄裡會印出讀到的個性與來源。

確認目前讀的是哪一份個性：`get` 的回應有 `soul_source`，值是 `soul.md`、`A1`，或 `A1（soul.md 讀取失敗：原因）`。沒有這個欄位代表部署的還是舊版程式。

## 測試

| 測試 | 指令 |
|---|---|
| 記憶規則（add、patch、remove、上限） | `docker run --rm --network none -v "$PWD/tools/cloud":/w:ro mcr.microsoft.com/playwright:v1.56.1-noble node /w/test_profile.js` |
| 部署前測裝置端 | 筆電執行 `tools/cloud/mock_server.js`（同樣的 302 轉址流程，記憶規則直接載入 `.gs`），`PROFILE_URL` 暫時指向 `http://<筆電 IP>:18080/exec` |

## 實測（2026-11-29）

讀取一次的耗時：

| 從哪裡讀 | 耗時 |
|---|---|
| 筆電 | 2.0 到 4.4 秒（第一次較慢，Apps Script 冷啟動） |
| ESP32-C3 | 8.6 到 10.1 秒，要連 script.google.com 與轉址後的 googleusercontent.com 兩條 TLS |
| ESP32-C3 寫入一次 | 6.6 到 6.8 秒 |

不在對話中讀的原因：ESP32 讀一次約 9 秒，對話開始後才讀的話，主人的第一句話會比記憶先到（實測模型回答「不知道」）；讀取和對話同時進行時，heap 最低掉到 22 KB。待機時讀、存在 flash，對話開始就帶著記憶，heap 最低 46 KB。

部署到 Google 後的實測：

| 步驟 | 結果 |
|---|---|
| 開機後讀取 | 10.1 秒，存進 flash |
| 「我最喜歡紫色」 | 模型呼叫 `memory`，`user` 新增一筆，寫入 6.8 秒 |
| 對話結束 | 自動重讀，9.2 秒後快取更新 |
| 下一次對話問「你知道我最喜歡什麼顏色嗎」 | 「我記得是紫色！」 |

有一次模型已經在指示裡看到「喜歡的顏色：紫色」，又新增一筆意思相同的。「記憶的用法」因此補上「寫之前先看上面有沒有記過，已經有的不要再 add，內容變了就用 patch」。

部署前用模擬伺服器實測：

| 步驟 | 結果 |
|---|---|
| 對話開始讀取 | 約 0.3 秒，`session.update` 2,588 bytes，回答套用個性設定 |
| 「請你記住我最喜歡紫色」 | 模型呼叫 `memory`，`user` 新增「主人喜歡紫色。」，用量 1% — 7/600 |
| 下一次對話問「你知道我最喜歡什麼顏色嗎」 | 「知道呀，你最喜歡紫色。」 |

