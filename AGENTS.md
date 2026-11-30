# AGENTS.md

給在本 repo 工作的 AI agent（Claude Code、Codex 等）與協作者的工作守則。

## 專案目標

一台 ESP32 小型集成機器人（目錄名 `xiaozhi-5cm`），目標如下：

1. 進入裝置的配網系統（裝置 AP 模式下的 `http://192.168.4.1`），讓它連上指定的 Wi-Fi。
2. 讓裝置能與 OpenAI ChatGPT 對話，需要時在主機端建立 bridge 轉接協定。
3. 驗證並接上 DeepSeek。
4. 以 public GitHub repo 公開本專案的程式碼與文件。

## 已知硬體事實

| 項目 | 值 | 來源 |
|---|---|---|
| 主機端裝置 | `/dev/ttyACM0`（`cdc_acm`） | `ls -l /dev/ttyACM0` |
| USB ID | `303a:1001` Espressif USB JTAG/serial debug unit | `lsusb` |
| 晶片 MAC | `9C:96:D5:xx:xx:xx`（完整值見本機 `device.env`） | `udevadm info` 的 `ID_SERIAL_SHORT` |
| 晶片 | ESP32-C3 (QFN32) rev v0.4，內建 4 MB flash | `esptool flash-id` |
| 板子 SKU | `xmini-c3-v3`（上游 `main/boards/xmini/c3-v3`） | 開機 log |
| 出廠韌體 | xiaozhi 2.3.0，ESP-IDF v5.5.4 | 開機 log |

詳見 `docs/01-device-recon.md`。上游板子定義預設 16 MB flash，本機要用 4 MB 分割表：Rust 韌體用 `rust/partitions.csv`，舊 C++ 韌體用上游 `partitions/v2/4m.csv`（`firmware/build.sh` 已處理）。

## 執行環境

- 建置、燒錄、序列埠監看、分析一律在 Docker 內執行。主機只做 docker、git 控制與檔案編輯。
- 一次性容器用 `docker run --rm`，帶 `--user $(id -u):$(id -g)`、`--memory`、`--cpus`、`--pids-limit`、`--log-opt max-size=10m --log-opt max-file=3` 與外層 `timeout`。預設 `--network none`，需要網路才開。
- 序列埠以 `--device /dev/ttyACM0` 傳入，並 `--group-add dialout`。
- 不在主機 Python 直接 `pip install`。容器內工具鎖版本。
- 不碰本機共用的 docker 資源：禁止任何 `prune`、`docker rmi`、刪除別人的 container。

## 燒錄與裝置安全

- 燒錄或抹除 flash 前，先用 `esptool.py read_flash` 完整備份出廠韌體到 `backup/`，並記錄 `chip_id`、`flash_id` 與 SHA256。
- `backup/` 內的出廠韌體可能含廠商程式與裝置金鑰，不進版控（列在 `.gitignore`）。
- 不對 eFuse 做任何寫入（`espefuse.py burn_*`）。這類操作不可逆。
- 改分割表、改 NVS、改 OTA 設定前先回報。

- 燒錄會讓裝置重開機。燒錄前先跑 `tools/ctl.sh status`，確認 `"standby": true`（沒有人正在跟它對話）再動手。
- 燒 merged binary 會覆寫 `0x9000` 的 NVS，已存的 Wi-Fi 會消失，燒完要跑 `tools/provision-wifi.sh`。

## 私人素材

- 使用者的家庭照片放 `assets/private/`（已列入 `.gitignore`），由它產生的點陣資料只出現在 `build/` 與 `rust/target/`。兩者都不進版控、不貼到 issue 或文件。
- 喚醒詞的真人錄音、合成語音與訓練快取放 `assets/private/kws/`，同樣不進版控。repo 只放訓練好的模型 `rust/assets/kws/`。
- 截圖若拍到全家福畫面，公開前要遮罩。
- 含照片的韌體產物不公開散布。

## 機密

- API key（OpenAI、DeepSeek 等）、Wi-Fi 密碼、`CONTROL_TOKEN`、`PROFILE_URL`、`PROFILE_SECRET` 只放 `device.env`，不進版控，不寫進文件與 commit message。
- repo 內只放 `device.env.example`，值用佔位字串。
- push 前掃描暫存區，確認沒有 key、密碼、出廠韌體映像。

## Git

- 作者信箱一律 `wicanr2@gmail.com`，用 repo-local 設定。
- commit message 用繁體中文，不放 `Claude-Session:` 連結。
- push、建立 repo、改 repo 可見性等對外動作先回報再執行。

## 文件

- 規劃、設計、量測結果寫成 markdown 放 `docs/`。
- 只記錄已驗證的事實並附來源（指令輸出、datasheet、上游 repo 路徑與 commit）。未驗證的推測標明為推測。
