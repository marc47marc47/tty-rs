# PuTTY 0.85 → tty-rs：Rust 重寫與整合評估

## 結論

可行。PuTTY 自己已經把 SSH 與 Serial 接到共同的後端介面；tty-rs 可以沿用這個分層概念，以 Rust 增加互動終端與 SSH 工作階段，並共用既有 egui、WebView、設定、封裝及唯讀 MCP。

建議第一階段是「在 tty-rs 內操作 SSH 與串口終端」，以既有 Rust SSH／終端解析庫實作，並以 PuTTY 的功能與行為作對照。這與逐一翻譯整個 PuTTY 套件的 C 檔案是不同範圍；完整套件另包含金鑰工具、agent、檔案傳輸、代理與轉發等功能。

本次完成來源驗證、程式分層與整合分析，尚未加入 SSH 連線或互動終端到執行中的 tty-rs，也尚未執行 SSH 互通測試。

## 來源與可重現性

- 指定來源：[PuTTY 0.85 tar.gz](https://the.earth.li/~sgtatham/putty/0.85/putty-0.85.tar.gz)。
- 壓縮檔 SHA-256：`13fd4db2936d03b73812a7bcc2a658e4dd29cc776a56c3670a7fc6f1a0ee8af8`。
- 與官方 [0.85 sha256sums](https://the.earth.li/~sgtatham/putty/0.85/sha256sums) 的 `putty-0.85.tar.gz` 項目一致。此為下載完整性核對，未另外驗證發布簽章。
- 本機來源在 `tmp/putty-0.85/`，壓縮檔在 `tmp/putty-0.85.tar.gz`。兩者均位於忽略的暫存區，不納入 Git。
- `test/inspect-putty.ps1` 可重現下載、雜湊核對、解壓與規模統計，結果存入 `tmp/putty-0.85-inventory.json`。

實際統計為 539 個 `.c`／`.h` 檔案，共 225,228 行，包含所有子目錄、註解、空行及測試，不能直接當成需要重寫的功能程式碼量。

| 原始檔 | 行數 | 主要責任 |
|---|---:|---|
| `terminal/terminal.c` | 8,185 | 終端狀態、控制序列、游標、畫面、歷史與互動 |
| `windows/window.c` | 5,950 | Windows 視窗、繪製、鍵盤及滑鼠整合 |
| `settings.c` | 1,139 | 設定序列化及預設值 |
| `ldisc.c` | 390 | 本機回顯、行編輯及輸入傳遞 |
| `windows/serial.c` | 468 | Windows 串口後端 |
| `unix/serial.c` | 596 | Unix 串口後端 |
| `pscp.c` | 2,390 | 獨立檔案傳輸工具 |
| `psftp.c` | 2,927 | 獨立 SFTP 用戶端工具 |

這些第三方來源不適用第一方每檔 1000 行限制；新增的 Rust／測試程式仍必須按責任拆檔遵守限制。

## 授權

來源包的 `LICENCE` 與[官方授權說明](https://www.chiark.greenend.org.uk/~sgtatham/putty/licence.html) 都是 MIT 授權，可修改、改寫及整合。若實際複製或改寫其中具有實質份量的程式碼，發行時須保留對應著作權與授權聲明。依賴的 Rust 套件仍須各自遵守授權。

目前只有功能與介面分析，沒有將 PuTTY C 原始碼加入 tty-rs 執行檔。正式實作前應確定採取功能相容的新實作，或包含需附帶 PuTTY 授權聲明的來源移植。

## 從原始碼確認的分層

| PuTTY 證據 | 意義 | tty-rs 對應 |
|---|---|---|
| `be_list.c` 註冊 `ssh_backend`、`serial_backend`、Telnet、Raw 等後端 | SSH 與串口可共用前端，不需分開成兩個應用程式 | 工作階段種類與後端選擇 |
| `putty.h:703` 的 `BackendVtable` | 後端提供 `init`、`send`、`sendbuffer`、`size`、`connected`、`free` 等行為 | 背景連線、輸入佇列、視窗大小及生命週期 |
| `putty.h:1088` 的 `SeatVtable` | 遠端輸出、登入互動與連線事件透過介面回到前端 | 有界事件佇列、驗證對話框及狀態事件 |
| `putty.h:1609` 的 `TermWinVtable` | 終端核心與實際字元、游標、剪貼簿、滑鼠及捲動繪製分開 | egui 終端格線 renderer 與輸入轉換 |
| `terminal/terminal.c:2046`、`:2183`、`:7876` | `term_init`、`term_size`、`term_data` 接管終端狀態 | 終端 parser 的建立、resize 與接收位元組 |
| `ldisc.c:74`、`:252` | `ldisc_create`、`ldisc_send` 處理輸入路徑 | 字元輸入、本機回顯、特殊鍵及貼上策略 |
| `windows/serial.c:439`、`unix/serial.c:570` | 相同後端介面，但支援能力不同 | 保留目前平台差異與明確錯誤 |
| Windows／Unix `CMakeLists.txt` | PuTTY、PuTTYgen、Pageant、PSCP、PSFTP 是不同建置目標 | 完整 PuTTY 套件不是單一終端畫面功能 |

PuTTY 的 Windows 串口後端另列出 DSR/DTR 流控；tty-rs 目前沒有這個選項。PuTTY 的 Unix 後端也沒有宣告固定 Mark／Space 同位檢查。相容性必須按平台與功能逐項對照，不能宣稱目前串口設定已與所有 PuTTY 選項完全一致。

## tty-rs 現況與需要的改動

| 現有模組 | 已有能力 | 整合時的改動 |
|---|---|---|
| `src/transport.rs`、`src/port.rs`、`src/portable_port.rs` | 串口、TCP Client／Server、UDP | 保留，另外接入 SSH 工作階段與 PTY |
| `src/worker.rs` | 背景 I/O、有界事件、停止與原始檔案傳輸 | 統一工作階段事件，增加 resize、EOF、退出碼及驗證提示 |
| `src/app.rs` | 一個目前工作的通訊 worker、計數與排程 | 增加多工作階段管理，才能讓串口與 SSH 同時保持連線 |
| `src/ui.rs` | UTF-8／HEX 接收文字、指令表與波形 | 保留除錯頁，新增可聚焦的互動終端頁 |
| `src/codec.rs` | HEX、文字、CRLF、CRC／校驗 | 繼續服務明確的原始訊框發送，不套用到 SSH 鍵盤輸入 |
| `src/settings.rs` | 操作設定與舊檔移轉 | 加入連線設定清單及主機信任資料的位置，不保存密碼 |
| `src/runtime.rs`、`src/protocol.rs` | 本機 WebView 與唯讀 MCP | 改成分工作階段狀態、終端尺寸、退出碼與錯誤 |

現有接收文字框不會解釋 ANSI／VT 控制序列。只新增 SSH socket 不能讓 `vim`、`top`、全螢幕選單正常運作；還要提供終端畫面狀態、游標、螢幕清除、替代畫面、色彩與輸入協定。

## 建議的 Rust 整合架構

```mermaid
flowchart TD
    UI[egui 工作階段分頁] --> SM[SessionManager]
    SM --> RAW[既有串口與 TCP／UDP worker]
    SM --> SSH[SSH worker 與 PTY]
    RAW --> RX[原始接收／HEX／波形]
    RAW --> TERM[終端解析與畫面狀態]
    SSH --> TERM
    TERM --> DRAW[egui 固定字格 renderer]
    SM --> SNAP[每個工作階段的診斷快照]
    SNAP --> MCP[唯讀 MCP 與 WebView]
```

`SessionManager` 必須允許至少一個 Serial 與一個 SSH 同時開啟，並為每個工作階段保留獨立接收、計數、錯誤及取消訊號。把 `SSH` 直接塞進目前單一 worker 的模式選單，只能切換連線，無法滿足同時操作。

建議分檔：`session/manager.rs`、`session/events.rs`、`ssh/client.rs`、`ssh/trust.rs`、`ssh/auth.rs`、`terminal/model.rs`、`terminal/input.rs`、`terminal/view.rs`。各檔維持 1000 行以下；現有 `app.rs` 不應繼續堆入整個 SSH UI／協定實作。

### 可採用的既有 Rust 元件

- [russh](https://docs.rs/russh/)：Rust 非同步 SSH 用戶端／伺服器庫，可處理連線、驗證與 channel。正式實作時再鎖定版本、功能與授權，並測試目標伺服器互通。
- [vt100](https://docs.rs/vt100/)：將終端位元組流解析成畫面及格子狀態，可作為 egui renderer 的候選基礎；它本身不提供整個 egui 視窗，也不代表已與 PuTTY 完整相容。
- egui：沿用現有版本，負責畫面與互動；多位元組字元、全形寬度、組合字、剪貼簿、IME 與字型 fallback 須另外驗證。

SSH 的密碼學、握手與驗證流程交給既有庫，整合工作集中於安全設定、主機信任、登入互動及 PTY／終端功能。

### 設定與記錄

- `etc/sessions.json`：工作階段名稱、類型、主機、埠、帳號、金鑰檔路徑、終端設定；不存密碼或私鑰內容。
- `etc/ssh_known_hosts`：已確認的 SSH 主機識別資料。首次連線顯示指紋供確認，已知主機識別變更時拒絕靜默接受。
- 驗證提示與密碼只走登入 UI 的專用事件，不經目前會記錄位元組的 `trace_data`／原始收發記錄路徑。
- SSH 互動輸入不經 CRC、HEX、排程或「附加 CRLF」處理，避免改寫控制鍵與使用者輸入。
- `logs/tty-rs_YYYYMMDD.log` 記錄工作階段識別、狀態、計數及錯誤。登入秘密及金鑰內容不寫入 log，也不放進 MCP 回應。
- MCP 預設查詢連線與診斷狀態；終端內容的公開範圍另設明確選項，避免把登入互動或遠端秘密混入既有全域接收歷史。

## 分期與驗收

### 第一階段：SSH 互動終端與串口共存

1. 工作階段分頁；原串口、HEX、波形、指令循環繼續可用。
2. SSH 帳密／金鑰登入、主機識別確認與取消、連線超時、正常退出及斷線錯誤。
3. PTY、終端尺寸更新、UTF-8、游標、色彩、替代畫面、方向鍵、Ctrl 組合鍵及貼上處理。
4. 串口可選「原始資料」或「互動終端」顯示；SSH 使用互動終端。
5. 多工作階段狀態接入 WebView 與唯讀 MCP。

驗收必須包含：串口與 SSH 同時連線；測試 SSH server 正常登入；未知／已知／變更主機識別；驗證失敗與取消；PTY resize；`vim`／`top` 手動互通；分段 UTF-8、全形字、替代畫面與按鍵；高輸出時有界記憶體與正常關閉；設定、log、MCP 不含登入秘密；三平台建置與現有部署回歸。

### 第二階段：常用 PuTTY 功能

連線設定管理、代理／跳板、SSH agent、所需的鍵盤互動驗證、連線保活、選取複製、捲動歷史搜尋與 Telnet。Telnet 必須實作協商與相應語意，不能只將 Raw TCP 更名。

### 第三階段：進階功能及套件工具

按需求增加連接埠轉發、SFTP／SCP、PuTTY 設定匯入、Pageant 相容／agent 管理及金鑰工具。每一項均需獨立的互通、授權與平台驗收，不能以第一階段完成來宣稱已完整重寫 PuTTY。

## 本次驗證範圍

已下載並核對指定原始碼、檢查上述前端／終端／後端／串口介面、統計來源規模並比對目前 tty-rs 的整合點。目前已加入 russh SSH worker、vt100 終端、egui 多工作階段與唯讀 MCP 診斷。受控 loopback 與 App 端到端測試已通過；獨立 OpenSSH、三平台發行及實機互動結果持續記錄於 `../TODO-putty-rust-integration.md`。不能以受控測試宣稱完整 PuTTY 相容。
