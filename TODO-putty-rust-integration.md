# PuTTY Rust 整合追蹤

目標：同一個 tty-rs 中同時使用串口與 SSH 互動終端，保留原始資料工具。此檔為執行與交接依據，配合 `docs/putty-rust-integration.md` 閱讀。

## 作業契約

- 狀態：TODO → IN_PROGRESS → READY_FOR_REVIEW → DONE；無法驗證使用 BLOCKED，不能以略過測試換取通過。
- 每項須記錄前置、產物、驗收證據、提交、未完成事項。編譯通過不等於功能或互通完成。
- 新功能以階段關卡交付；未通過上游契約，不開始下游整合。不得將第一版宣稱為完整 PuTTY 重寫。
- 保留原有未提交分析成果；不得重設、覆蓋或刪除無關變更。
- 每個第一方原始碼檔案不超過 1000 行。沿用 bin/etc/data/test/tmp/logs 與根目錄 WebView 啟動器慣例。
- 證據：`tmp/verify/<task-id>/<run-id>/`。不得放入秘密、真實私鑰或登入內容。
- 每個階段需獨立提交，Git 不保存 binary、使用者設定、log 或測試秘密。

## 固定架構

egui → SessionManager → 各自獨立的 Raw／Serial 或 SSH worker → 帶 SessionId、Generation 的事件 → 原始顯示／波形或終端模型 → egui renderer。

SessionManager 是狀態唯一擁有者。MCP/WebView 讀取篩選後快照，不操作 worker。renderer 不直接操作網路；終端模型不依賴 egui。

- SessionId 不重用；每次重連增加 generation。過期事件、登入或信任回覆均不得改變新連線。
- SSH：Disconnected → Connecting → AwaitingHostTrust → Authenticating → OpeningPty → Ready → Closing → Closed。已知主機可跳過信任等待，各階段可 Failed。
- TCP Server 的 Listening 不等於 Ready。
- 原始訊框經 HEX/CRC/CRLF；終端輸入與終端協定回覆不經此路徑。
- 同一接收資料分送畫面及波形，計數只能累積一次。
- SSH 登入秘密不實作內容 Debug，不進入設定、普通事件、log、快照或 MCP。
- 預設 8 個工作階段。每連線接收上限 1 MiB、事件最多 8 KiB；採背壓，不靜默丟資料。取消走獨立路徑。
- UI 輪巡處理連線，不執行阻塞 DNS、登入、I/O 或 join。
- 連線/握手總時限 15 秒，提示等待 120 秒，關閉最多 5 秒；不自動重連或重送輸入。
- 終端：xterm-256color、80×24、2000 行歷史；resize 50ms 合併為最新尺寸。
- SSH 採 russh 0.65.4；終端採 vt100 0.18.1；使用既有庫處理 SSH 協定與密碼學。
- 設定放 etc：版本化 sessions 設定、OpenSSH 格式 known-hosts；不保存密碼/私鑰內容/passphrase，不啟動自動連線。
- 缺少新設定時從舊設定建立預設 Raw 設定，移轉可重跑、不重複；損壞/未知版本不可覆寫。
- 第一版不公開 SSH 終端內容到 MCP。既有四工具保持相容，原始資料查詢綁定預設 Raw 連線，不隨 UI 焦點切換。

## 任務清單

下表的「驗收」是必須執行的檢驗，不是目前已通過的宣稱。

| ID | 狀態 | 前置 | 目的及產物 | 驗收 |
|---|---|---|---|---|
| P00-01 | DONE | — | 保存 TODO、架構及討論紀錄 | 本文件存在，每項有前置與驗收；現況不宣稱 SSH 已實作 |
| P00-02 | DONE | P00-01 | 記錄現況基線與原有變更 | 保存 Git 差異、fmt/test/Clippy/行數及既有部署結果，失敗分類 |
| P01-01 | DONE | P00-02 | 共用 ID、generation、狀態、命令、事件、能力、錯誤契約 | 非法狀態、錯誤 ID、過期 generation/request ID 均拒絕，不影響別的連線 |
| P01-02 | DONE | P01-01 | DONE，可注入分段、延遲、錯誤與滿載 | 事件順序可重現，不需要真實帳號或系統服務 |
| P01-03 | IN_PROGRESS | P01-01 | DONE、授權與終端能力探針 | 三平台編譯；必要畫面、模式及查詢回覆能力均有實例，不足即阻塞 |
| P02-01 | DONE | P01-01,P01-02 | SessionManager，獨立狀態/計數/取消/焦點 | 兩連線交錯資料不串台；關閉 A 不影響 B |
| P02-02 | IN_PROGRESS | P02-01 | DONE、輪巡與取消生命週期 | 滿載仍能取消、不越記憶體上限、不餓死 B，5秒內終止 |
| P02-03 | DONE | P02-02 | 重連與可重入關閉 | 舊 Ready/資料/錯誤不改變新畫面、計數或提示 |
| P03-01 | IN_PROGRESS | P02-03 | DONE Serial/TCP/UDP worker 適配 | 舊測試通過，Server Listening 語意保留，平台限制明確報錯 |
| P03-02 | IN_PROGRESS | P03-01 | 分開原始訊框與終端輸入 | 啟用 HEX/CRC/CRLF 後，方向鍵/Ctrl-C 輸出仍符合終端編碼 |
| P03-03 | IN_PROGRESS | P03-02 | 計數、排程、檔案、波形歸屬工作階段 | 一次接收只計一次；換頁不換排程目標；關閉 A 後 B 正常 |
| P04-01 | IN_PROGRESS | P01-03 | 終端畫面模型與有限歷史 | 逐格比較游標移動、清除、覆寫、捲動、替代畫面及 resize |
| P04-02 | DONE | P04-01 | Unicode 與分段解析 | 整批/逐byte/不同切點結果一致，全形與組合字不破壞鄰格 |
| P04-03 | IN_PROGRESS | P04-01,P03-02 | 按鍵、貼上、模式及終端查詢回覆 | 位元組精確比較；中段查詢回覆當時游標；原 session 回覆，不重送文字 |
| P05-01 | DONE | P01-03 | loopback SSH 測試 server，記錄 PTY/尺寸/輸入 | 獨立暫存/埠，結束不殘留，不碰真實帳號/私鑰/known-hosts |
| P05-02 | IN_PROGRESS | P02-03,P05-01 | 主機信任、僅本次/記住/取消 | 未確認不得登入、變更識別拒絕、寫入失敗不能宣稱已記住 |
| P05-03 | IN_PROGRESS | P05-02 | 密碼、私鑰、加密私鑰驗證 | 成功/失敗/缺失/取消/過期皆有測試；不支援方式明確報錯，秘密不進通用路徑 |
| P05-04 | IN_PROGRESS | P05-03,P04-03 | PTY、shell、I/O、resize、EOF、exit | server 收到正確尺寸；PTY/shell 失敗不得 Ready；一次終止事件 |
| P05-05 | IN_PROGRESS | P05-04,P02-02 | 各登入階段的取消、超時及負載 | 連線/信任/登入/滿載可取消，守時限，不自動重送 |
| P06-01 | IN_PROGRESS | P03-03,P05-05 | egui 工作階段分頁與設定 | Serial+SSH 同時連線，切換不斷線，關閉對象正確 |
| P06-02 | IN_PROGRESS | P04-02,P04-03,P06-01 | 終端格線、游標、選取/貼上/IME、resize | 畫面符合模型；輸入只到聚焦終端；設定欄不漏按鍵；IME只送一次 |
| P06-03 | IN_PROGRESS | P05-03,P06-01 | 主機/信任/登入對話框 | 兩登入不交換回覆；關閉取消對應提示；過期提示不作用於重連 |
| P07-01 | IN_PROGRESS | P06-01 | 設定移轉與原子保存 | 缺失/舊版/損壞/未知版/寫入失敗/不同cwd/重跑移轉，不破壞舊檔 |
| P07-02 | IN_PROGRESS | P05-05,P06-03 | 分 session 日誌及秘密隔離 | 用測試秘密字串掃設定/log/事件/MCP/封裝，均不得找到秘密 |
| P07-03 | IN_PROGRESS | P06-01,P07-02 | MCP session 列表與按ID診斷、WebView | 未知ID報錯、換頁不影響查詢、時間新鮮、保留四舊工具、無寫入操作 |
| P08-01 | IN_PROGRESS | P06-03,P07-03 | 完整上下游受控E2E | 遠端唯一標記→正確終端/計數/診斷，另一 Raw 連線不受影響 |
| P08-02 | IN_PROGRESS | P08-01 | 獨立 OpenSSH 互通 | 密碼/金鑰/PTY/resize/exit/主機識別/斷線；缺環境明列BLOCKED，不裝系統服務 |
| P08-03 | TODO | P08-02 | 三平台互動與硬體驗收 | vim編輯儲存退出、top resize、中文/複製貼上、串口並行；記錄OS/server/裝置，不以模擬冒充硬體 |
| P09-01 | IN_PROGRESS | P08-01,P07-01 | 三平台乾淨建置、授權與封裝 | 乾淨checkout建置，行數/授權通過，不包含設定、log或私鑰 |
| P09-02 | IN_PROGRESS | P09-01,P08-02 | 實際發行包部署測試 | 解壓後不同cwd啟動、WebView/egui、HTTP/stdio、SSH、設定、關閉/重啟；不可替用開發binary |
| P09-03 | IN_PROGRESS | P09-02 | 完成矩陣與交接 | 所有支援聲明可追證，P08-03未驗項目明列，不宣稱完整PuTTY |

## 驗證入口

保留 verify.ps1 及原有 build/pack/package smoke 入口。新增測試群組：session_contract、raw_regression、terminal_model、terminal_input、ssh_integration、diagnostics、package_integration。

必須記錄實際命令、平台、版本、exit code、測試名稱及結果，不能只寫「通過」。與被測端同一個函式庫的測試不能替代獨立 OpenSSH 互通。

## 預設決策

- DEC-001：第一版只有 SSH 互動終端與串口共存，進階功能延後。
- DEC-002：egui 操作、WebView 監看、MCP 唯讀。
- DEC-003：工作階段獨立，不能用模式切換冒充並行。
- DEC-004：依相依與關卡推進，阻塞不可略過。
- DEC-005：SSH互動內容與秘密不進一般log/MCP。
- DEC-006：先契約及受控測試，再UI、獨立互通及實機。
- DEC-007（2026-12-29）：rz/sz 走終端內 ZMODEM（SSH 與串口／TCP 終端）；SFTP/SCP 仍為 FUT-05。DEC-001「進階功能延後」的其餘項目不變。

## 議題與討論

| ID | 狀態 | 議題 | 決策前必須確認 |
|---|---|---|---|
| FUT-01 | DEFERRED | Telnet | 協商/登入範圍與server |
| FUT-02 | DEFERRED | 代理/跳板 | 種類、認證及取消 |
| FUT-03 | DEFERRED | Agent/鍵盤互動 | 各OS介面及秘密生命週期 |
| FUT-04 | DEFERRED | Port forwarding | 綁定、可見性、生命週期 |
| FUT-05 | DEFERRED | SFTP/SCP | 覆寫、取消、進度、恢復 |
| FUT-06 | DEFERRED | PuTTY設定匯入 | 欄位與不支援項目回報 |
| FUT-07 | DEFERRED | Pageant/金鑰工具 | 相容範圍、授權及既有庫 |
| FUT-08 | DEFERRED | SSH內容公開MCP | 明確授權及撤回 |
| FUT-09 | DEFERRED | DSR/DTR | 平台、驅動及硬體驗收 |
| FUT-10 | 見另檔 | 終端速度、版面精簡、rz/sz（ZMODEM） | 項目、契約與驗證紀錄在 `TODO-terminal-speed-ui-zmodem.md` |

新增 ISSUE 格式：日期／提出者／問題／重現步驟／證據／影響ID／方案／決策／須重跑驗證。修改 DEC 時保留舊紀錄，禁止覆寫歷史。

## 執行紀錄

- 本輪起始：既有分析文件、README、建置行數檢查及inspect-putty腳本尚有未提交變更；保留。
- P00-01：已保存追蹤文件；無SSH功能完成宣稱。
- P00-02：驗證證據在 `tmp/verify/P00-02/initial/`，包含原始差異、既有驗證、加入核心後驗證、建置、封裝及部署 log；需依實際退出碼完成關卡判定。
- P01-01：新增 `session` 核心契約與 manager。已測試 ID 不重用、最多8個、SSH未登入/PTY不得Ready、串口與SSH狀態/計數隔離、取消隔離、過期generation拒絕、終端輸入/訊框能力限制。尚缺信任/登入請求ID與秘密回覆契約，不能標DONE。
- 核心支援原型：`session_mailbox` 為128事件/1MiB有界佇列，拒絕時退回原事件；已測試滿載不丟資料、取消不經佇列、輪巡讓另一連線有進度。此為契約驗證原型，尚未接入真正worker，不代表P02-02已完成。
- 驗證：13項測試通過，fmt、Clippy `-D warnings`、30個第一方來源行數限制通過。證據 `with-session.log`。
- 實際產品仍使用原有單一通訊worker；尚無SSH登入、終端繪製或多分頁功能。不得以目前核心測試對外宣稱SSH已可使用。
- P00-02 最終結果：Windows Release建置、封裝、解壓後HTTP/stdio MCP四工具、原生WebView載入、設定/日誌保存與正常結束均通過（build.log、pack.log、deploy.log）。修正Git Bash PATH誤用Windows find的來源掃描問題，明確使用/usr/bin/find。初次建置時編輯中的腳本造成讀取失敗，停止後以穩定檔案重跑全流程通過。
- 交接位置：P01-01仍IN_PROGRESS。下一步先補齊信任/登入請求ID及秘密回覆契約，再完成P01-02可控後端與P01-03相依能力驗證，才可將P02核心原型接入實際worker。不得跳過這些關卡直接宣稱可用SSH。

## 2026-12-24 實作與驗證紀錄

- 已加入 SessionManager、專用一次性登入提示、獨立取消、有界佇列、SSH worker、VT 模型、egui 多分頁／終端、版本化 SSH 設定及唯讀 MCP 工作階段工具。
- Windows：`verify.ps1` exit 0；包含真實 loopback SSH 密碼／未加密與加密私鑰、識別變更拒絕、滿載取消、原始 TCP 回歸、兩個 SSH 加 Raw 的 App 端到端隔離測試。證據 `tmp/verify-ssh.log`。
- `build.sh` Windows release exit 0，證據 `tmp/build-ssh.log`。此處的受控 SSH server 也使用 russh，不能代替獨立互通。
- 新增 Linux CI 專用 OpenSSH fixture：只使用暫存金鑰、loopback 與獨立設定，不修改使用者 authorized_keys 或安裝常駐服務。實際 CI 結果尚待記錄。
- OpenSSH 測試預設 ignored，需要 `bash test/openssh-interop.sh` 提供環境；不得將預設跳過當作通過。
- P08-03 實體串口、三平台互動、vim/top 尚未驗收；授權資料與新發行包部署正在驗證。未宣稱全部階段完成。
