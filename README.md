# tty-rs

Rust 串列通訊與 SSH 終端助手。egui 提供完整操作介面，根目錄原生 WebView 啟動器提供即時狀態與 log，並可開啟 egui。支援 Windows、macOS、Linux 的原生建置；本機目前驗證 Windows，其餘平台由 GitHub Actions 建置驗證。

## 啟動與目錄

| 平台 | 雙擊啟動器 |
|---|---|
| Windows | `tty-rs.exe` |
| macOS | `tty-rs.app` |
| Linux | `tty-rs`，或它第一次啟動後在旁邊產生的 `tty-rs.desktop`（帶圖示） |

三個平台的啟動器都在安裝根目錄，雙擊即開啟 WebView 監看視窗，不需要終端機或其他參數。

Linux 補充：執行檔本身沒有圖示，而且 GNOME 的檔案管理員不會用雙擊執行程式。啟動器每次啟動時會讓根目錄的 `tty-rs.desktop` 指向目前的安裝位置（資料夾搬移後自動更正）。要加入應用程式選單，在終端機執行一次 `./tty-rs --install-desktop-entry`，它會寫入 `~/.local/share/applications/tty-rs.desktop`；`./tty-rs --remove-desktop-entry` 移除。安裝路徑含 `%` 時桌面項目無法啟動程式，會明確拒絕並記錄原因。

如果 Linux 上啟動器要等二、三十秒才出現視窗：GTK 啟動時會透過 D-Bus 尋找桌面服務，在有 D-Bus 但沒有完整桌面工作階段的環境（遠端執行、精簡的視窗管理員、CI）裡，它會等到 25 秒逾時才繼續。這是環境的狀況，視窗出現後功能正常；一般桌面環境不會發生。

啟動器在需要時啟動 `bin/serial-assistant-rust[.exe] --hidden`，開啟 WebView 監看視窗。點「開啟 egui 操作介面」即可操作串列埠。關閉啟動器時會要求它啟動的後端儲存設定並結束；已獨立啟動的後端不會被關閉。

```text
tty-rs[.exe] / tty-rs.app    根目錄 WebView 啟動器
tty-rs.desktop              Linux 啟動器自己產生的桌面項目（不在發行包內）
bin/                        egui 執行檔，以及內建的 rz／sz 程式 rzsz[.exe]
etc/app.json                本機服務埠（預設 17777）
etc/settings.json           自動儲存的原始資料操作設定
etc/sessions.json           SSH 連線設定（不含密碼）
etc/ssh_known_hosts         明確確認後記住的 SSH 主機識別
data/webview/               WebView 引擎資料（macOS 使用非持久模式）
data/[DB_NAME]/             未來資料庫的指定位置；目前無業務資料庫
test/                       部署測試及固定測試資料
tmp/                        作業暫存與發行封裝
logs/tty-rs_YYYYMMDD.log     每日應用程式紀錄
logs/rzsz_YYYYMMDD.log       內建 rz／sz 程式的每日紀錄（開始、結果、檔案數與位元組數）
assets/icon.png             應用程式圖示
```

路徑由安裝根目錄解析，不受啟動時工作目錄影響。可設定 `TTY_RS_HOME` 覆寫。原始碼開發模式使用專案目錄。

## 編譯與打包

安裝 Rust MSVC 工具鏈／Visual Studio C++ Build Tools（Windows）；macOS 需要 Xcode Command Line Tools；Linux 需要 GTK3、WebKitGTK 4.1、pkg-config、OpenSSL 開發套件、X11 及 CJK 字型。Windows 使用系統 WebView2 Runtime，macOS 使用 WKWebView，Linux 使用 WebKitGTK。

Ubuntu 依賴：

```bash
sudo apt-get install libgtk-3-dev libwebkit2gtk-4.1-dev libxdo-dev libssl-dev pkg-config fonts-noto-cjk libxkbcommon-x11-0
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
- 串列埠與鮑率可直接輸入，或按欄位旁的「選」從清單挑選；串列埠清單在每次打開時重新整理。
- Modbus CRC16（低位元組在前）、累加和補數及 XOR。起始位元組從 1 起算；校驗插在排除的尾端之前，最後才附加文字 CRLF。HEX 不附加 CRLF。
- 原始檔案發送與接收原始資料記錄。檔案不套用文字編碼、CRLF 或校驗。接收畫面可儲存 UTF-8。
- 波形每個位元組一個樣本，有號／無號 8 位元、每頁 500 筆、最近 100,000 筆歷史。
- 收發檢視與每日 log。顯示緩衝區有上限；原始接收檔不受畫面上限影響。
- 舊 SSCOM INI 多指令匯入，保留非 ASCII 舊內容的原始位元組，以 HEX 避免誤轉碼。
- 首次使用且沒有本機設定時，相容讀取先前 LocalAppData 中的 Rust JSON／C# XML 設定，之後存入 `etc/settings.json`。

UDP 單次指令的應用程式上限為 65,507 位元組，作業系統／網路設定可能有更低限制；檔案分塊成多個 datagram。TCP 的每批接收資料不代表遠端應用層訊框邊界。

## SSH 與互動終端

在「SSH」頁按「+」開啟連線視窗，輸入主機、埠與帳號後建立工作階段；可同時保留原串口／TCP／UDP 和最多七個 SSH 工作階段。切換 SSH 分頁不會中斷其他連線。首次連線顯示主機指紋，選擇僅本次、記住或取消；已記住的主機識別變更會拒絕登入。

金鑰路徑留空使用密碼；指定 OpenSSH 私鑰檔時詢問 passphrase，未加密金鑰留空即可。設定只保存主機、帳號及檔案路徑，不保存密碼、passphrase 或私鑰內容。工作階段不會自動重連或重送輸入。

終端支援 UTF-8、全形／組合字、ANSI 色彩、替代畫面、游標、方向鍵、Ctrl／Alt、F1–F12、括號貼上與尺寸更新。鍵盤與滑鼠比照 PuTTY：所有按鍵（含 Tab、Esc、方向鍵與 Ctrl+C、Ctrl+V、Ctrl+X 等控制字元）都送給遠端程式；拖曳選取放開即複製，雙擊選一個字、三擊選整行；滑鼠右鍵、Shift+Insert 或 Ctrl+Shift+V 貼上；Ctrl+Shift+C 複製選取範圍（沒有選取時複製整頁）；Shift+PageUp／PageDown 回看歷史，打字即回到最新畫面。SSH 登入後終端自動取得鍵盤，密碼欄按 Enter 即登入。貼上最多 64 KiB，移除 ESC 並將換行正規化為 CR。「終端」頁可將既有串口／TCP 當互動終端，輸入繞過 HEX、CRC 與附加 CRLF；UDP 不開放互動輸入。

版面：視窗第一列是主分頁（接收、多條指令、波形、收發檢視、SSH、終端）。SSH 頁不顯示串列埠設定，第二列是工作階段分頁（狀態色點、名稱、×），其餘空間都是終端，主機、狀態、尺寸、流量與錯誤在底部狀態列。其他頁的連線設定為一列，資料位元、同位、停止位元、流量控制、DTR、RTS 收在「進階」；附加校驗設定收在發送區的「校驗」按鈕。

SSH 的協定與驗證由 russh 處理；未加入 Telnet、agent、跳板、轉發或 SFTP，並非完整 PuTTY 重寫。三平台互動、vim/top 與實體串口並行仍需依 TODO 實機驗收。

## 檔案傳輸（rz／sz）

SSH 終端與串口／TCP 終端內建 ZMODEM，對應遠端的 lrzsz：

- 上傳：在遠端執行 `rz`，程式跳出選檔視窗（可多選，一次最多 64 個），選完即開始傳送。
- 下載：在遠端執行 `sz 檔案…`，程式跳出資料夾選擇視窗，預設停在上次使用的資料夾。
- 進度、速度與「取消」按鈕在底部狀態列。傳輸期間鍵盤輸入暫停；結束後狀態列顯示結果。
- 在選檔或選資料夾視窗按取消，會通知遠端放棄並回到提示字元。超過 60 秒沒有選擇也會自動放棄。

行為與限制：

- 下載不覆寫既有檔案，同名會存成 `檔名 (1).副檔名`。傳輸中的檔案先寫成 `.part`，完成才改名；取消或失敗會刪除。
- 遠端提供的檔名只取最後一段並去除路徑、控制字元與 Windows 保留名，檔案一律存進所選資料夾。
- 遠端已有同名檔時，lrzsz 的 `rz` 預設會略過；狀態列會顯示「略過 N 個」，不會當成上傳成功。
- 串口／TCP 只在「終端」頁勾選「互動終端」時偵測 rz／sz，避免影響一般原始資料收發。正在定時發送或發送檔案時會拒絕傳輸。UDP 不支援。
- 不支援續傳、拖放上傳，也不支援 4 GiB 以上的檔案（ZMODEM 位移為 32 位元）。遠端要求執行指令（ZCOMMAND）一律拒絕。
- 傳輸的位元組只計入收發流量，不進接收畫面、波形、收發檢視、原始資料記錄、log 與 MCP；檔名與路徑也不寫入 log 與 MCP。

### 內建的 rz／sz 程式

`bin/rzsz[.exe]` 是 Rust 寫的 `rz`、`sz`，給沒有安裝 lrzsz 的主機使用，與終端這一側共用同一套 ZMODEM 引擎，不含任何圖形介面相依：

```bash
rzsz rz [--directory 資料夾]     # 接收，預設存到目前資料夾
rzsz sz 檔案 [檔案…]             # 傳送
```

- 把執行檔複製或連結成 `rz`、`sz` 就可以不帶子命令，用法與 lrzsz 相同。桌面程式也接受 `serial-assistant-rust --rz […]`、`--sz 檔案…`。
- 經由標準輸入與輸出傳輸。在 Unix 終端執行時會以 `stty` 切換成原始模式並在結束時還原；Windows 主控台不支援，只能經由管線使用。
- 為相容 lrzsz，接受並忽略 `-b -e -q -v -E -p -Z -8` 與對應的長選項。同名檔案一律改名保存，因此不接受 `-y`（覆寫）。`rz` 不接受檔名參數。
- 結束碼：成功 0；傳輸失敗、取消或有檔案失敗 1；參數錯誤、檔案或資料夾不存在 2。
- 安裝在本程式的目錄結構內時，每次執行會在 `logs/rzsz_YYYYMMDD.log` 記錄開始與結果（不含檔名）；單獨複製到別處時不會建立紀錄資料夾。
- Linux 與 macOS 的 `rzsz` 由各平台建置產生（本機只驗證過 Windows 版）。

驗證狀態：自動化測試涵蓋協定向量、收送對接與錯誤注入、經由真實 SSH worker 與 TCP worker 的端到端傳輸，以及兩個 `rzsz` 程序以作業系統管線互傳。內建的 `rz`／`sz` 與終端共用同一套引擎，所以這些測試本身不能證明與 GNU lrzsz 相容。

與 GNU lrzsz 的相容性另有獨立驗證（2026-12-29，GNU lrzsz 0.12.21、OpenSSH 8.9、Ubuntu 22.04）：

- `test/zmodem_lrzsz.rs`：引擎與內建 `rzsz` 分別對真實的 `sz`、`rz` 以管線互傳，雙向內容相同。
- `test/openssh_lrzsz.rs`：經由真實 SSH 連線與真實終端（PTY），上傳、下載回來比對、同名改名、遠端同名略過、拒絕邀請、中途取消；另外量測按鍵回顯、5 MB 輸出，並實際操作 `vi` 與 `top`。

這兩組測試預設略過，需要 lrzsz 與隔離的 OpenSSH 伺服器；Linux CI 會經由 `test/openssh-interop.sh` 執行。lrzsz 不在 PATH 時可用 `TTY_RS_LRZSZ_SZ`、`TTY_RS_LRZSZ_RZ` 指定啟動命令。

尚未驗證：實體串口上的 rz／sz（目前只有經 TCP 的自動化測試）、原生選檔視窗與進度列在真實傳輸中的操作、其他版本的 lrzsz 與有延遲的網路。狀態見 [追蹤文件](TODO-terminal-speed-ui-zmodem.md)。

## MCP 即時診斷

隨 app 啟動的唯讀 MCP endpoint：`http://127.0.0.1:17777/mcp`。提供相容 MCP 2025-11-25 的初始化與 JSON-RPC 工具：

| 工具 | 查詢 |
|---|---|
| `get_status` | 目前模式、連線、傳輸、排程、錯誤、收發計數與更新時間 |
| `get_logs` | 當日日誌尾端，`lines` 1–1000，預設 100；`program` 可選 `tty-rs`（預設）或 `rzsz` |
| `list_ports` | app 最近重新整理的串列埠清單 |
| `get_receive_history` | 預設 Raw 連線最近 16,000 字接收文字及 500 個波形位元組 |
| `list_sessions` | 各工作階段 ID、generation、狀態、計數、結束碼，以及 rz／sz 傳輸狀態 |
| `list_transfers` | 每個工作階段進行中的 rz／sz 傳輸（方向、已傳位元組、總量）與最近一次的結果（結果代碼、完成／略過／失敗檔案數、位元組數、時間） |
| `get_session_status` | 用 `session_id` 查詢指定工作階段診斷 |

SSH 畫面、登入秘密與金鑰內容不公開到 MCP／WebView；傳輸的檔名、路徑與失敗訊息原文也不公開，只提供計數與結果代碼；原有接收查詢固定指向 Raw 連線，不跟隨 SSH 焦點。MCP 不會操作裝置或發送指令。服務只綁定 loopback，檢查 HTTP Host／Origin；WebView 每秒更新，app 狀態快照由實際收發事件更新。錯誤會回報為錯誤，不會偽造連線狀態。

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
python test/ui-smoke.py bin/serial-assistant-rust.exe 4
python test/deploy-smoke.py 17777
python test/package-smoke.py tmp/tty-rs-0.1.0-windows-x86_64.tar.gz
```

`ui-smoke.py` 以 `--check-ui` 啟動程式，檢查實際的 GPU 繪製結果並輸出截圖與終端頂端座標；第二個參數是主分頁編號（0–5，預設 5）。`deploy-smoke.py` 必須先啟動安裝後的 app，會檢查 health、即時狀態、log、MCP 初始化及全部工具。`package-smoke.py` 使用 Python 3.12+，會在 `tmp` 解壓指定平台的封裝，自行啟動隱藏桌面程式，測試 HTTP／stdio MCP、原生 WebView 頁面載入、設定／日誌保存及正常結束；需要有圖形桌面的本機環境。Windows 也可執行 `./verify.ps1`。

測試包含校驗向量、HEX、分段 UTF-8、INI 原始位元組、C# 設定移轉、JSON 往返、波形歷史、TCP／UDP、MCP lifecycle、live HTTP 狀態更新與 Origin 拒絕。GitHub Actions 在三個 OS 執行測試、Clippy、原生建置與封裝，並上傳可下載的發行 artifact。實體串列埠、各平台 UI 及安裝環境仍需實機驗證。

圖示（終端提示符號加串列方波）由內建 image_gen 製作，原始生成規格在 `assets/icon-prompt.txt`。Windows 可執行檔內嵌 16 到 256 像素共八種尺寸的 ICO；24 像素以下由 `build_icon.rs` 對齊像素格重畫，因為原圖縮到那麼小線條會糊掉。egui 與 WebView 視窗、儀表板頁面使用同一張圖；macOS 封裝產生 ICNS；Linux 由桌面項目指向 `assets/icon.png`。

本專案是通用通訊工具，未加入 PalmSens 診斷、量測或 MethodSCRIPT 指令產生邏輯。

PuTTY 0.85 的來源分層、授權與 SSH／終端整合規劃，見 [Rust 重寫與整合評估](docs/putty-rust-integration.md)。實作及驗證狀態以 [分階段追蹤](TODO-putty-rust-integration.md) 為準。終端速度、版面精簡與 rz／sz 的項目、契約與驗證紀錄見 [TODO-terminal-speed-ui-zmodem.md](TODO-terminal-speed-ui-zmodem.md)。
