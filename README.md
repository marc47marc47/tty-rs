# tty-rs

Rust 串列通訊與 SSH 終端助手。egui 提供完整操作介面，根目錄原生 WebView 啟動器提供即時狀態與 log，並可開啟 egui。支援 Windows、macOS、Linux 的原生建置；本機目前驗證 Windows，其餘平台由 GitHub Actions 建置驗證。

## 啟動與目錄

| 平台 | 雙擊啟動器 |
|---|---|
| Windows | `tty-rs.exe` |
| macOS | `tty-rs.app` |
| Linux | `tty-rs`（桌面環境須允許執行） |

啟動器在需要時啟動 `bin/serial-assistant-rust[.exe] --hidden`，開啟 WebView 監看視窗。點「開啟 egui 操作介面」即可操作串列埠。關閉啟動器時會要求它啟動的後端儲存設定並結束；已獨立啟動的後端不會被關閉。

```text
tty-rs[.exe] / tty-rs.app    根目錄 WebView 啟動器
bin/                        egui 執行檔
etc/app.json                本機服務埠（預設 17777）
etc/settings.json           自動儲存的原始資料操作設定
etc/sessions.json           SSH 連線設定（不含密碼）
etc/ssh_known_hosts         明確確認後記住的 SSH 主機識別
data/webview/               WebView 引擎資料（macOS 使用非持久模式）
data/[DB_NAME]/             未來資料庫的指定位置；目前無業務資料庫
test/                       部署測試及固定測試資料
tmp/                        作業暫存與發行封裝
logs/tty-rs_YYYYMMDD.log     每日應用程式紀錄
assets/icon.png             應用程式圖示
```

路徑由安裝根目錄解析，不受啟動時工作目錄影響。可設定 `TTY_RS_HOME` 覆寫。原始碼開發模式使用專案目錄。

## 編譯與打包

安裝 Rust MSVC 工具鏈／Visual Studio C++ Build Tools（Windows）；macOS 需要 Xcode Command Line Tools；Linux 需要 GTK3、WebKitGTK 4.1、pkg-config、OpenSSL 開發套件、X11 及 CJK 字型。Windows 使用系統 WebView2 Runtime，macOS 使用 WKWebView，Linux 使用 WebKitGTK。

Ubuntu 依賴：

```bash
sudo apt-get install libgtk-3-dev libwebkit2gtk-4.1-dev libxdo-dev libssl-dev pkg-config fonts-noto-cjk
```

在目標作業系統執行（Windows 使用 Git Bash）：

```bash
source ./setenv.app
bash ./build.sh
bash ./pack-release.sh --no-build
```

`setenv.app` 啟用安裝根目錄、`bin` PATH 和專案暫存區。`build.sh` 執行格式與每檔 1000 行限制檢查，編譯桌面程式及 WebView 啟動器並放到指定位置。`pack-release.sh` 預設先建置，再於 `tmp/tty-rs-VERSION-OS-ARCH.tar.gz` 產生可攜封裝；只包含預設設定，不含使用者設定、接收資料或紀錄。`third-party/` 保存鎖定依賴的版本、來源與授權文字；缺少上游文字的項目會明列供審查。打包需要 Python 3。

Windows 亦可使用 `./build.ps1`。原始碼執行：

```bash
cargo run --locked --bin serial-assistant-rust
cargo run --locked --bin serial-assistant-rust -- --preview
```

`--preview` 約兩秒自動結束且不啟動 MCP、不寫入使用者設定。`TTY_RS_FONT` 可指定 CJK 字型檔；預設尋找 Windows 微軟正黑體、macOS PingFang、Linux Noto Sans CJK。

## 通訊功能

- 串列埠枚舉／手動埠號、自訂鮑率、5–8 資料位元、DTR／RTS。
- Windows 保留無／奇數／偶數／固定 1／固定 0 同位檢查、1／1.5／2 停止位元、XON/XOFF、RTS/CTS 及混合流控。macOS／Linux 的移植層明確拒絕尚未提供的固定同位元、1.5 停止位元與混合流控；所有組合仍受實際驅動程式限制。
- TCP Client、單一目前連線的 TCP Server（離線後繼續監聽）、UDP。本機／遠端欄位格式為 `主機:埠`，IPv6 使用 `[::1]:777`。
- UTF-8／HEX 收發、分段 UTF-8 解碼、文字附加 CRLF、接收時間戳記、置頂、收發計數。
- 手動／定時發送、多條指令編輯、選取發送、依順序及各列延遲循環。Ctrl + Enter 發送。
- Modbus CRC16（低位元組在前）、累加和補數及 XOR。起始位元組從 1 起算；校驗插在排除的尾端之前，最後才附加文字 CRLF。HEX 不附加 CRLF。
- 原始檔案發送與接收原始資料記錄。檔案不套用文字編碼、CRLF 或校驗。接收畫面可儲存 UTF-8。
- 波形每個位元組一個樣本，有號／無號 8 位元、每頁 500 筆、最近 100,000 筆歷史。
- 收發檢視與每日 log。顯示緩衝區有上限；原始接收檔不受畫面上限影響。
- 舊 SSCOM INI 多指令匯入，保留非 ASCII 舊內容的原始位元組，以 HEX 避免誤轉碼。
- 首次使用且沒有本機設定時，相容讀取先前 LocalAppData 中的 Rust JSON／C# XML 設定，之後存入 `etc/settings.json`。

UDP 單次指令的應用程式上限為 65,507 位元組，作業系統／網路設定可能有更低限制；檔案分塊成多個 datagram。TCP 的每批接收資料不代表遠端應用層訊框邊界。

## SSH 與互動終端

在「SSH 終端」頁輸入主機、埠與帳號後建立工作階段；可同時保留原串口／TCP／UDP 和最多七個 SSH 工作階段。切換 SSH 分頁不會中斷其他連線。首次連線顯示主機指紋，選擇僅本次、記住或取消；已記住的主機識別變更會拒絕登入。

金鑰路徑留空使用密碼；指定 OpenSSH 私鑰檔時詢問 passphrase，未加密金鑰留空即可。設定只保存主機、帳號及檔案路徑，不保存密碼、passphrase 或私鑰內容。工作階段不會自動重連或重送輸入。

終端支援 UTF-8、全形／組合字、ANSI 色彩、替代畫面、游標、方向鍵、Ctrl／Alt、F1–F12、括號貼上與尺寸更新。選取後複製；Ctrl+Shift+C 複製目前畫面。貼上最多 64 KiB，移除 ESC 並將換行正規化為 CR。「原始終端」頁可將既有串口／TCP 當互動終端，輸入繞過 HEX、CRC 與附加 CRLF；UDP 不開放互動輸入。

SSH 的協定與驗證由 russh 處理；未加入 Telnet、agent、跳板、轉發或 SFTP，並非完整 PuTTY 重寫。三平台互動、vim/top 與實體串口並行仍需依 TODO 實機驗收。

## MCP 即時診斷

隨 app 啟動的唯讀 MCP endpoint：`http://127.0.0.1:17777/mcp`。提供相容 MCP 2025-11-25 的初始化與 JSON-RPC 工具：

| 工具 | 查詢 |
|---|---|
| `get_status` | 目前模式、連線、傳輸、排程、錯誤、收發計數與更新時間 |
| `get_logs` | 當日日誌尾端，`lines` 1–1000，預設 100 |
| `list_ports` | app 最近重新整理的串列埠清單 |
| `get_receive_history` | 預設 Raw 連線最近 16,000 字接收文字及 500 個波形位元組 |
| `list_sessions` | 各工作階段 ID、generation、狀態、計數與結束碼 |
| `get_session_status` | 用 `session_id` 查詢指定工作階段診斷 |

SSH 畫面、登入秘密與金鑰內容不公開到 MCP／WebView；原有接收查詢固定指向 Raw 連線，不跟隨 SSH 焦點。MCP 不會操作裝置或發送指令。服務只綁定 loopback，檢查 HTTP Host／Origin；WebView 每秒更新，app 狀態快照由實際收發事件更新。錯誤會回報為錯誤，不會偽造連線狀態。

只接受 stdio 的 MCP client 可使用：

```json
{
  "mcpServers": {
    "tty-rs": {
      "command": "/absolute/install/path/bin/serial-assistant-rust",
      "args": ["--mcp"],
      "env": {"TTY_RS_HOME": "/absolute/install/path"}
    }
  }
}
```

Windows command 加上 `.exe`。此程序轉接到同一個執行中 app；請先啟動 app。stdio 的 stdout 只輸出 MCP JSON 訊息。

## 測試

```bash
cargo fmt --check
cargo test --locked --features webview
cargo clippy --locked --features webview --all-targets -- -D warnings
python test/deploy-smoke.py 17777
python test/package-smoke.py tmp/tty-rs-0.1.0-windows-x86_64.tar.gz
```

`deploy-smoke.py` 必須先啟動安裝後的 app，會檢查 health、即時狀態、log、MCP 初始化及全部工具。`package-smoke.py` 使用 Python 3.12+，會在 `tmp` 解壓指定平台的封裝，自行啟動隱藏桌面程式，測試 HTTP／stdio MCP、原生 WebView 頁面載入、設定／日誌保存及正常結束；需要有圖形桌面的本機環境。Windows 也可執行 `./verify.ps1`。

測試包含校驗向量、HEX、分段 UTF-8、INI 原始位元組、C# 設定移轉、JSON 往返、波形歷史、TCP／UDP、MCP lifecycle、live HTTP 狀態更新與 Origin 拒絕。GitHub Actions 在三個 OS 執行測試、Clippy、原生建置與封裝，並上傳可下載的發行 artifact。實體串列埠、各平台 UI 及安裝環境仍需實機驗證。

圖示由內建 image_gen 製作，原始生成規格在 `assets/icon-prompt.txt`。Windows 可執行檔內嵌 ICO、egui／WebView 使用相同圖示；macOS 封裝產生 ICNS。

本專案是通用通訊工具，未加入 PalmSens 診斷、量測或 MethodSCRIPT 指令產生邏輯。

PuTTY 0.85 的來源分層、授權與 SSH／終端整合規劃，見 [Rust 重寫與整合評估](docs/putty-rust-integration.md)。實作及驗證狀態以 [分階段追蹤](TODO-putty-rust-integration.md) 為準。
