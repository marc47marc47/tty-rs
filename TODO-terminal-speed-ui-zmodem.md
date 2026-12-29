# 終端速度、介面精簡與 rz/sz（ZMODEM）追蹤

目標：SSH 終端回顯即時且大量輸出不卡；全程式版面精簡（SSH 終端上方 9 列變 2 列）；SSH 與串口／TCP 終端在遠端執行 `rz`／`sz` 時自動完成檔案傳輸。

本檔是執行、交接與議題紀錄的唯一依據。與 `TODO-putty-rust-integration.md` 並行有效；兩者衝突時以較嚴格者為準。

**目前狀態：2026-12-29 使用者以 `/goal 完成TODO-terminal-speed-ui-zmodem.md` 指示開工。各項目狀態見第 6 節，執行紀錄見第 10 節。**

---

## 0. 執行者規則（每次作業前先讀完）

1. **一次只做一個項目**。只做該項目「檔案」欄列出的檔案；其他檔案不准動。
2. **前置未 DONE 不得開始**。前置是 READY_FOR_REVIEW 也不行。
3. **第 3 節的介面契約不准改**（名稱、參數、型別、行為）。覺得契約有錯：停止，在第 9 節新增 ISSUE，狀態改 BLOCKED。
4. **規格沒寫的事不要自己發明**。不確定就停下來開 ISSUE，不要猜。
5. 狀態流轉：`TODO → IN_PROGRESS → READY_FOR_REVIEW → DONE`；無法驗證用 `BLOCKED`。只有審查者能改成 DONE。
6. 完成定義：該項目「驗收」每一條都實際執行且通過，加上第 7 節的共用關卡全部通過。**編譯通過不等於完成。不得用略過、刪除、放寬測試換取通過。**
7. 驗證一律用 **Bash 工具**執行，不用 PowerShell。
8. 不提交 commit、不 push，除非使用者要求。不得 reset、checkout、stash 或刪除既有未提交變更。
9. 每個第一方原始檔 ≤ 1000 行；本檔已預先規劃拆檔，照「檔案」欄建立新檔，不要把東西塞進舊檔。
10. 不新增任何相依套件，不改 `Cargo.lock`。`Cargo.toml` 只允許新增 `[[test]]` 區段。
11. 介面文字一律繁體中文。程式識別字與註解沿用專案原有的英文慣例。
12. 秘密與隱私：密碼、passphrase、終端內容、**傳輸的檔名與路徑**不得進入 log、MCP 快照、測試輸出。
13. 找檔案用 `rg` 或 Glob／Grep 工具；查程序用 `psw.exe`、結束程序用 `killw.exe`。
14. 每個項目完成時，在第 10 節「執行紀錄」加一筆，格式見該節；證據檔放 `tmp/verify/<項目ID>/<執行序號>/`。

---

## 1. 範圍

| 做 | 不做 |
|---|---|
| SSH 回顯延遲、輸出吞吐、繪製成本 | SFTP／SCP（仍是 putty TODO 的 FUT-05） |
| 全程式版面精簡 | 更換字型、配色、主題 |
| ZMODEM 上傳（遠端 `rz`）與下載（遠端 `sz`） | XMODEM、YMODEM、Kermit |
| SSH 終端與串口／TCP 終端的 rz/sz | UDP 模式的 rz/sz（明確拒絕） |
| 取消、逾時、CRC 錯誤重送、進度顯示 | 下載續傳、拖放上傳、覆寫既有檔案 |

---

## 2. 架構

### 2.1 資料流

```
SSH：  russh channel ──▶ ssh_client::run ──▶ Detector ──┬─▶ Notice::Event(Received) ─▶ Workspace::poll ─▶ Terminal ─▶ terminal_view
                                                          └─▶ ssh_transfer（阻塞執行緒：zmodem_send／zmodem_receive + zmodem_files）
                                                                 │ 位元組經有界通道回到 run，再寫入 channel
                                                                 └─▶ Notice::Transfer(Offer｜Progress｜Finished) ─▶ Workspace ─▶ transfer_ui

串口： Transport ──▶ worker::run ──▶ Detector ──┬─▶ Event::Received ─▶ App::poll ─▶ 接收畫面／波形／終端
                                                 └─▶ worker_transfer（在 worker 執行緒內直接跑 zmodem_send／zmodem_receive）
                                                        └─▶ Event::TransferOffer｜TransferProgress｜TransferDone ─▶ App ─▶ transfer_ui
```

### 2.2 分層（上游 → 下游，下游只能依賴上游）

| 層 | 模組 | 所在 crate | 依賴 | 禁止依賴 |
|---|---|---|---|---|
| L1 編解碼 | `zmodem`、`zmodem_detect` | lib | std | egui、tokio、russh、檔案系統 |
| L2 傳輸引擎 | `zmodem_transfer`、`zmodem_send`、`zmodem_receive` | lib | L1、std | egui、tokio、russh、檔案系統 |
| L3 檔案層 | `zmodem_files` | lib | L2 的 trait、`std::fs` | egui、tokio、russh |
| L4 工作階段契約 | `session`（既有，擴充） | lib | std | 其餘全部 |
| L5 傳輸橋接 | `ssh_transfer`（lib）、`worker_transfer`（bin） | — | L1–L4、tokio 或 Transport | egui |
| L6 狀態 | `workspace`、`workspace_transfer`、`app` | bin | L4、L5 | 直接讀寫 socket |
| L7 介面 | `ui`、`connection_ui`、`workspace_ui`、`ssh_form`、`transfer_ui`、`terminal_view` | bin | L6、egui | 網路、阻塞 I/O（原生檔案對話框除外） |

### 2.3 新增檔案（共 12 個）

| 檔案 | crate | 用途 | 建立於 |
|---|---|---|---|
| `src/zmodem.rs` | lib | 常數、CRC、標頭與子封包編碼、`Parser` | P13-01 |
| `src/zmodem_detect.rs` | lib | 啟動偵測器 `Detector` | P13-03 |
| `src/zmodem_transfer.rs` | lib | 共用型別、`Link`／`Source`／`Sink` trait | P13-04 |
| `src/zmodem_send.rs` | lib | `send_files` | P13-06 |
| `src/zmodem_receive.rs` | lib | `receive_files` | P13-07 |
| `src/zmodem_files.rs` | lib | `sanitize`、`DiskSource`、`DiskSink` | P13-05 |
| `src/ssh_transfer.rs` | lib | SSH 與引擎之間的橋接執行緒 | P14-02 |
| `src/workspace_transfer.rs` | bin | `Workspace` 的傳輸狀態處理 | P14-03 |
| `src/transfer_ui.rs` | bin | 選檔對話框、進度列、摘要文字（SSH 與串口共用） | P14-03 建立，P14-04 擴充 |
| `src/worker_transfer.rs` | bin | 串口 worker 內的傳輸流程 | P15-01 |
| `src/connection_ui.rs` | bin | 串列埠連線列與進階列 | P12-02 |
| `src/ssh_form.rs` | bin | 新增 SSH 連線視窗 | P12-06 |

測試新增：`test/support/zmodem.rs`（P13-04）、`test/zmodem_loopback.rs`（P13-04 建立，P13-06 至 P13-08 擴充）、`test/zmodem_lrzsz.rs`（P13-09）。

測試替身的引用方式（固定，不要另創）：

- `test/support/zmodem.rs` 第一行放 `#![allow(dead_code)]`。
- `test/zmodem_loopback.rs`：`#[path = "support/zmodem.rs"] mod support;`
- `test/support/ssh.rs`：`#[path = "zmodem.rs"] pub mod zmodem_support;`（`src/app_tests.rs` 經由 `crate::ssh_fixture::zmodem_support` 取用，`src/main.rs` 不用改）。

### 2.4 執行緒模型

- UI 執行緒：只做輪巡、繪製、開原生對話框。不做網路與檔案讀寫。
- SSH：每條連線一個 tokio task（既有）。傳輸時另開一條 `spawn_blocking` 執行緒跑引擎與檔案 I/O，兩者以有界通道交換位元組。
- 串口：既有 worker 執行緒。傳輸期間引擎直接在 worker 執行緒內阻塞執行；取消靠 `AtomicBool`。

---

## 3. 介面契約（凍結，不准改）

### 3.1 `src/zmodem.rs`

```rust
pub const ZPAD: u8 = b'*';
pub const ZDLE: u8 = 0x18;
pub const XON: u8 = 0x11;
pub const ZBIN: u8 = b'A';
pub const ZHEX: u8 = b'B';
pub const ZBIN32: u8 = b'C';
pub const ZRQINIT: u8 = 0;   pub const ZRINIT: u8 = 1;   pub const ZSINIT: u8 = 2;
pub const ZACK: u8 = 3;      pub const ZFILE: u8 = 4;    pub const ZSKIP: u8 = 5;
pub const ZNAK: u8 = 6;      pub const ZABORT: u8 = 7;   pub const ZFIN: u8 = 8;
pub const ZRPOS: u8 = 9;     pub const ZDATA: u8 = 10;   pub const ZEOF: u8 = 11;
pub const ZFERR: u8 = 12;    pub const ZCRC: u8 = 13;    pub const ZCHALLENGE: u8 = 14;
pub const ZCOMPL: u8 = 15;   pub const ZCAN: u8 = 16;    pub const ZFREECNT: u8 = 17;
pub const ZCOMMAND: u8 = 18; pub const ZSTDERR: u8 = 19;
pub const ZCRCE: u8 = b'h';  pub const ZCRCG: u8 = b'i'; pub const ZCRCQ: u8 = b'j'; pub const ZCRCW: u8 = b'k';
pub const CANFDX: u8 = 0x01; pub const CANOVIO: u8 = 0x02; pub const CANFC32: u8 = 0x20; pub const ESCCTL: u8 = 0x40;
/// 8 個 CAN(0x18) 接 8 個 BS(0x08)
pub const ABORT: [u8; 16] = [0x18,0x18,0x18,0x18,0x18,0x18,0x18,0x18,8,8,8,8,8,8,8,8];
pub const MAX_PAYLOAD: usize = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding { Hex, Bin16, Bin32 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header { pub kind: u8, pub data: [u8; 4] }
impl Header {
    pub fn new(kind: u8, data: [u8; 4]) -> Self;
    /// 位移以 little-endian 放入 data（data[0] 是最低位元組）
    pub fn with_offset(kind: u8, offset: u32) -> Self;
    pub fn offset(&self) -> u32;
}

pub fn crc16(data: &[u8]) -> u16;   // CRC-16/XMODEM：多項式 0x1021，初值 0，不反射
pub fn crc32(data: &[u8]) -> u32;   // CRC-32/IEEE：與 zlib 相同
pub fn encode_header(header: Header, encoding: Encoding, escape_all: bool, out: &mut Vec<u8>);
/// wide=true 用 CRC32，否則 CRC16
pub fn encode_data(payload: &[u8], end: u8, wide: bool, escape_all: bool, out: &mut Vec<u8>);

#[derive(Debug, PartialEq, Eq)]
pub enum Token {
    Header(Header, Encoding),
    Data { payload: Vec<u8>, end: u8 },
    BadCrc,
    Cancel,
}

#[derive(Default)]
pub struct Parser { /* 私有 */ }
impl Parser {
    /// 消耗 input 直到產生一個 Token 或 input 用完。回傳（已消耗位元組數, Token）。
    /// 呼叫者以 `&input[已消耗..]` 重複呼叫，直到回傳 (input.len(), None)。
    pub fn step(&mut self, input: &[u8]) -> (usize, Option<Token>);
}
```

### 3.2 `src/zmodem_detect.rs`

```rust
pub struct Hit {
    pub direction: crate::zmodem_transfer::Direction,
    /// 從 18 位元組 hex 標頭的第一個 '*' 起，到本次輸入結尾
    pub rest: Vec<u8>,
}
pub struct Scan {
    /// 可以立刻送往終端的位元組
    pub passthrough: Vec<u8>,
    pub hit: Option<Hit>,
}
#[derive(Default)]
pub struct Detector { /* 私有：最多保留 17 位元組 */ }
impl Detector {
    pub fn feed(&mut self, data: &[u8]) -> Scan;
    /// 是否有保留中的半截標頭
    pub fn pending(&self) -> bool;
    /// 交出保留的位元組並清空（逾時或停用偵測時呼叫）
    pub fn flush(&mut self) -> Vec<u8>;
}
```

### 3.3 `src/zmodem_transfer.rs`

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction { Upload, Download }   // 從本機使用者角度：Upload = 遠端在跑 rz

#[derive(Debug)]
pub enum Request { Upload(Vec<std::path::PathBuf>), Download(std::path::PathBuf) }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo { pub name: String, pub size: Option<u64>, pub modified: Option<u64> }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub index: usize,          // 從 0 起算
    pub count: usize,          // 0 表示未知（下載時）
    pub name: String,
    pub bytes: u64,
    pub total: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileStatus { Done, Skipped, Failed(String) }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileResult { pub name: String, pub bytes: u64, pub status: FileStatus }
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ending { Completed, Cancelled, RemoteCancelled, Failed(String) }

#[derive(Debug)]
pub struct Outcome {
    pub ending: Ending,
    pub files: Vec<FileResult>,
    /// 傳輸結束後尚未消耗、應交還終端的位元組
    pub leftover: Vec<u8>,
    /// 引擎實際消耗的位元組數：含 initial，**不含 leftover**（leftover 之後會當一般接收資料再計一次）
    pub wire_in: u64,
    pub wire_out: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct Timing { pub frame: std::time::Duration, pub retries: u32 }
impl Default for Timing { /* frame = 10 秒，retries = 5 */ }

pub trait Link {
    /// 最多等 timeout。Ok(0) 表示逾時；Err 表示連線已斷。timeout 為 0 時不得阻塞。
    fn read(&mut self, buf: &mut [u8], timeout: std::time::Duration) -> std::io::Result<usize>;
    /// 全部寫完才回傳（背壓在此發生）
    fn write(&mut self, data: &[u8]) -> std::io::Result<()>;
    fn cancelled(&self) -> bool;
    fn progress(&mut self, progress: &Progress);
}
pub trait Source {
    fn count(&self) -> usize;
    fn open(&mut self, index: usize) -> std::io::Result<FileInfo>;
    fn read(&mut self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize>;
    fn close(&mut self);
}
pub trait Sink {
    fn create(&mut self, info: &FileInfo) -> std::io::Result<()>;
    fn write(&mut self, data: &[u8]) -> std::io::Result<()>;
    fn finish(&mut self) -> std::io::Result<()>;
    fn discard(&mut self);
}

// 以下只供 zmodem_send、zmodem_receive 使用（crate 內部），同樣不准改
pub(crate) enum Stop { Timeout, Cancelled, RemoteCancelled, Closed }
pub(crate) struct Wire<'a> { /* link、Parser、輸入緩衝、計數 */ }
impl<'a> Wire<'a> {
    /// initial 先放進輸入緩衝
    pub(crate) fn new(link: &'a mut dyn Link, initial: &[u8]) -> Self;
    /// 取下一個 Token，最多等 timeout。先檢查 link.cancelled()（真則 Err(Cancelled)）。
    /// 向 link 讀取時每次最多等 100 毫秒，以便重新檢查取消。
    /// Token::Cancel 轉成 Err(RemoteCancelled)；link 讀取錯誤轉成 Err(Closed)。
    pub(crate) fn next(&mut self, timeout: std::time::Duration) -> Result<Token, Stop>;
    /// 不阻塞版本：沒有完整 Token 時回 Ok(None)
    pub(crate) fn poll(&mut self) -> Result<Option<Token>, Stop>;
    pub(crate) fn send(&mut self, data: &[u8]) -> Result<(), Stop>;
    /// 最多等 timeout，從尚未解析的輸入開頭吃掉最多 2 個 b'O'；遇到其他位元組就停，不吃
    pub(crate) fn skip_oo(&mut self, timeout: std::time::Duration);
    pub(crate) fn link(&mut self) -> &mut dyn Link;
    /// 回傳（leftover, wire_in, wire_out）
    pub(crate) fn finish(self) -> (Vec<u8>, u64, u64);
}
```

### 3.4 `src/zmodem_send.rs`、`src/zmodem_receive.rs`、`src/zmodem_files.rs`

```rust
// zmodem_send.rs
/// announce=true：自己先送 b"rz\r" 與 ZRQINIT（扮演遠端 sz，只有測試替身用）。
/// 產品程式一律傳 false，initial 內含對方的 ZRINIT。
pub fn send_files(link: &mut dyn Link, source: &mut dyn Source, initial: &[u8],
                  announce: bool, timing: Timing) -> Outcome;

// zmodem_receive.rs
/// 一開始必定先送 ZRINIT。initial 可為空，或內含對方的 ZRQINIT。
pub fn receive_files(link: &mut dyn Link, sink: &mut dyn Sink, initial: &[u8],
                     timing: Timing) -> Outcome;

// zmodem_files.rs
pub fn sanitize(name: &str) -> String;
pub fn unique_path(dir: &std::path::Path, name: &str) -> std::path::PathBuf;
pub struct DiskSource { /* 私有 */ }
impl DiskSource { pub fn new(paths: Vec<std::path::PathBuf>) -> Self; }
impl Source for DiskSource { /* … */ }
pub struct DiskSink { /* 私有 */ }
impl DiskSink {
    pub fn new(dir: std::path::PathBuf) -> Self;
    pub fn saved(&self) -> &[std::path::PathBuf];
}
impl Sink for DiskSink { /* … */ }
impl Drop for DiskSink { /* 等同 discard() */ }
```

### 3.5 `src/session.rs`（擴充既有型別）

```rust
pub enum Event { /* 既有四種 */ Counted { received: u64, sent: u64 } }
pub enum Command { /* 既有四種 */ Upload(Vec<std::path::PathBuf>), Download(std::path::PathBuf), CancelTransfer }
```

- `validate_command`：三個新命令都要求 `state == Ready`（否則 `NotReady`）；`kind == Udp` 回 `Unsupported`；`Upload` 的清單為空或超過 64 個回 `Unsupported`。
- `apply(Counted)`：要求 `state == Ready`（否則 `NotReady`）；`received`、`sent` 以 `checked_add` 累加，溢位回 `Overflow`；回傳 `Ok(None)`。

### 3.6 `src/ssh_client.rs`、`src/ssh_transfer.rs`

```rust
// ssh_client.rs
pub type Wake = std::sync::Arc<dyn Fn() + Send + Sync>;
pub enum TransferNotice {
    Offer(Direction),
    Progress(Progress),
    Finished { ending: Ending, files: Vec<FileResult> },
}
pub enum Notice { /* 既有三種 */ Transfer { identity: Identity, notice: TransferNotice } }
/// 與 start 相同，另外在每一則 Notice 成功送出後呼叫 wake()
pub fn start_with(runtime: &tokio::runtime::Handle, profile: Profile, identity: Identity,
                  cancel: Cancellation, known_hosts: PathBuf, wake: Wake) -> Connection;
/// 簽章不變；內部呼叫 start_with，wake 為空函式
pub fn start(/* 原本五個參數 */) -> Connection;

// ssh_transfer.rs
pub struct Running {
    pub to_engine: tokio::sync::mpsc::Sender<Vec<u8>>,       // 容量 256
    pub from_engine: tokio::sync::mpsc::Receiver<Vec<u8>>,   // 容量 16
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub task: tokio::task::JoinHandle<Outcome>,
}
/// 必須在 tokio 執行環境內呼叫。progress 在引擎執行緒被呼叫，不得阻塞。
pub fn spawn(request: Request, initial: Vec<u8>,
             progress: Box<dyn Fn(Progress) + Send>) -> Running;
```

### 3.7 `src/worker.rs`（擴充既有型別）

```rust
pub enum Command { /* 既有五種 */ Upload(Vec<PathBuf>), Download(PathBuf) }
pub enum Event {
    /* 既有七種 */
    TransferOffer(Direction),
    TransferProgress(Progress),
    TransferDone { ending: Ending, files: Vec<FileResult>, wire_in: u64, wire_out: u64 },
}
pub struct Worker {
    /* 既有欄位 */
    pub zmodem: Arc<AtomicBool>,            // true 才偵測；UI 每幀寫入
    pub cancel_transfer: Arc<AtomicBool>,   // UI 設 true 即取消邀請或進行中的傳輸
}
```

### 3.8 `src/transfer_ui.rs` 與 UI 狀態

```rust
pub enum TransferState {
    Offered(Direction),
    Active { direction: Direction, progress: Option<Progress>, started: std::time::Instant },
}
/// 開原生對話框。Upload 用 pick_files()；Download 用 pick_folder() 並以 last_dir 為起始目錄。
/// 使用者按取消回傳 None。
pub fn ask(direction: Direction, last_dir: &str) -> Option<Request>;
/// 畫進度列；回傳 true 表示使用者按了「取消」。
pub fn status(ui: &mut egui::Ui, state: &TransferState) -> bool;
pub fn summary(ending: &Ending, files: &[FileResult], direction: Direction) -> String;
pub fn human(bytes: u64) -> String;
```

- `Tab`（`src/workspace.rs`）新增 `pub transfer: Option<TransferState>` 與 `pub notice: Option<String>`（最近一次傳輸摘要）。
- `App`（`src/app.rs`）新增 `pub transfer: Option<TransferState>`、`pub advanced: bool`、`pub checksum_open: bool`。
- `Workspace` 新增 `pub wake: Option<Wake>`、`pub form_open: bool`、`pub poll_time: Duration`。
- `Settings`（`src/settings.rs`）新增 `pub download_dir: String`，預設空字串。

---

## 4. ZMODEM 協定參考（實作只需要這一節）

### 4.1 CRC

| 函式 | 定義 | 檢查值 |
|---|---|---|
| `crc16` | 多項式 0x1021、初值 0、不反射、無終值 XOR | `crc16(b"123456789") == 0x31C3` |
| `crc32` | 反射多項式 0xEDB88320、初值 0xFFFFFFFF、終值 XOR 0xFFFFFFFF | `crc32(b"123456789") == 0xCBF43926` |

### 4.2 ZDLE 跳脫

編碼（`escape_all == false`）：下列 9 個位元組輸出為 `ZDLE, b ^ 0x40`，其餘原樣輸出。

`0x18 0x10 0x11 0x13 0x0D 0x90 0x91 0x93 0x8D`

編碼（`escape_all == true`）：除上述外，凡 `b & 0x60 == 0` 也輸出 `ZDLE, b ^ 0x40`；`0x7F` 輸出 `ZDLE, 0x6C`；`0xFF` 輸出 `ZDLE, 0x6D`。

解碼（讀到 `ZDLE` 後的下一個位元組 `c`）：

| `c` | 結果 |
|---|---|
| `0x68`–`0x6B`（ZCRCE/G/Q/W） | 子封包結束記號（只在資料模式的內容位置有效） |
| `0x6C` | `0x7F` |
| `0x6D` | `0xFF` |
| `c & 0x60 == 0x40` | `c ^ 0x40` |
| 其他 | 無效：資料模式產生 `Token::BadCrc` 並回到搜尋模式；標頭模式放棄該標頭 |

解碼二進位標頭與資料時，未跳脫的 `0x11 0x13 0x91 0x93` 一律丟棄。

### 4.3 標頭格式

CRC 的計算範圍一律是 `kind` 加 4 個 `data` 位元組（共 5 位元組）。

| 編碼 | 位元組序列 |
|---|---|
| Hex | `* * ZDLE B`，接 7 位元組（kind、data×4、crc16 高位、crc16 低位）的 14 個**小寫** hex 字元，接 `0x0D 0x8A`；`kind` 不是 ZACK 也不是 ZFIN 時再接 `0x11` |
| Bin16 | `* ZDLE A`，接 7 位元組（kind、data×4、crc16 高位、低位），逐位元組做 ZDLE 跳脫 |
| Bin32 | `* ZDLE C`，接 9 位元組（kind、data×4、crc32 的 4 位元組 **little-endian**），逐位元組做 ZDLE 跳脫 |

解析 Hex 標頭時大小寫 hex 都接受；標頭後面的 `0x0D`、`0x0A`、`0x8A`、`0x11` 當雜訊略過。

`data` 的兩種用法：

- 位移類（ZRPOS、ZDATA、ZEOF、ZACK、ZCRC）：32 位元 little-endian。
- 旗標類（ZRINIT、ZFILE）：`data[3]` 是 ZF0。ZRINIT 的 `data[0] | data[1] << 8` 是接收緩衝大小，0 表示可串流。

### 4.4 資料子封包

`內容（跳脫）` + `ZDLE` + `end` + `CRC（跳脫）`。CRC 的計算範圍是「未跳脫的內容」接「`end` 一個位元組」。CRC16 先送高位；CRC32 送 little-endian。

CRC 寬度由**開啟這個資料段的標頭編碼**決定：Hex 與 Bin16 用 CRC16，Bin32 用 CRC32。

| `end` | 接收端動作 | 之後 |
|---|---|---|
| ZCRCG | 不回應 | 繼續收子封包 |
| ZCRCQ | 回 ZACK(目前位移) | 繼續收子封包 |
| ZCRCE | 不回應 | 回到搜尋標頭 |
| ZCRCW | 回 ZACK(目前位移) | 回到搜尋標頭 |

`kind` 為 ZSINIT、ZFILE、ZDATA、ZCOMMAND、ZSTDERR 的標頭之後必定接資料子封包；其他標頭之後不接。

### 4.5 `Parser` 狀態

1. **搜尋**：丟棄位元組直到看見 `*`（一個以上）接 `ZDLE` 接 `A`／`B`／`C`。
2. **標頭**：依 4.3 讀完並驗 CRC。CRC 錯或格式錯：不產生 Token，回到搜尋。正確：產生 `Token::Header`；若該 `kind` 會接資料則進入資料模式，否則回到搜尋。
3. **資料**：依 4.4 累積。CRC 正確產生 `Token::Data`；CRC 錯、無效跳脫、內容超過 `MAX_PAYLOAD`：產生 `Token::BadCrc` 並回到搜尋。
4. **取消**：任何狀態下連續收到 5 個 `0x18`，產生 `Token::Cancel` 並回到搜尋。

### 4.6 ZFILE 的檔案資訊

內容為 `檔名` + `0x00` + `"{大小十進位} {修改時間八進位秒} 100644 0 {剩餘檔案數} {剩餘位元組數}"` + `0x00`，以 ZCRCW 結束。ZFILE 標頭的 `data` 為 `[0, 0, 0, 1]`。

- 修改時間為 `None` 時寫 `0`。
- 剩餘檔案數 = `count - index`（含本檔）。
- 剩餘位元組數 = 本檔大小（不去查後面檔案的大小）。
- 範例：唯一一個檔案 `a.txt`、5 位元組、時間未知 → `a.txt\0` + `5 0 100644 0 1 5` + `\0`，即 4.10 最後一個向量。

接收端解析：檔名取到第一個 `0x00`；其後以空白分隔，第 1 欄是十進位大小、第 2 欄是八進位時間；缺欄位就當 `None`。

### 4.7 上傳流程 `send_files`（我方是傳送端，遠端在跑 `rz`）

`等待(…)` 的意思：等下一個 Token，最多 `timing.frame`；逾時就重送括號內的東西；連續逾時 `timing.retries` 次則以 `Failed("逾時")` 結束。任何等待中收到 `Token::Cancel`、ZCAN、ZABORT：以 `RemoteCancelled` 結束。每個迴圈檢查 `link.cancelled()`：為真則寫出 `ABORT`，以 `Cancelled` 結束。

1. `announce` 為真：寫出 `b"rz\r"` 與 Hex ZRQINIT。
2. 等待（`announce` 時重送 ZRQINIT，否則不重送）直到收到 ZRINIT。記下：`wide = ZF0 & CANFC32 != 0`、`escape_all = ZF0 & ESCCTL != 0`、`window = data[0] | data[1] << 8`。收到 ZCHALLENGE：回 Hex ZACK，`data` 原樣帶回。
3. 對每個檔案 `index`：
   1. `source.open(index)` 失敗：記 `Failed`，換下一個檔案。
   2. 送 ZFILE 標頭（`wide` 用 Bin32，否則 Bin16）與 4.6 的子封包。
   3. 等待（重送 ZFILE 與子封包）：
      - ZRPOS(n)：`offset = min(n, 檔案大小)`，進 4。
      - ZSKIP：記 `Skipped`，換下一個檔案。
      - ZNAK：立刻重送 ZFILE 與子封包。
      - ZCRC：讀完整個檔案算 `crc32`，回 Hex ZCRC（位移欄放 CRC 值），繼續等待。
      - ZRINIT：忽略，繼續等待。
   4. 送 ZDATA(offset) 標頭（編碼同 ZFILE），然後迴圈：
      - 從 `offset` 讀最多 1024 位元組，得 `n`。
      - `n == 0`：送長度 0、`end = ZCRCE` 的子封包，進 5。
      - 判斷是否最後一塊：`offset + n >= 開檔時的大小` 或 `n < 1024`。
      - `window != 0`：`end = ZCRCW`，送出後等待 ZACK（重送 ZDATA 與該塊）。
      - `window == 0`：最後一塊用 ZCRCE，其餘用 ZCRCG。
      - `offset += n`；每 100 毫秒呼叫一次 `link.progress`。
      - 以 `link.read(buf, 0)` 做不阻塞檢查：收到 ZRPOS(m) 則 `offset = m` 並重新送 ZDATA(m) 標頭後繼續；ZACK 忽略；ZSKIP 記 `Skipped` 並換下一個檔案。
      - 是最後一塊：進 5。
   5. 送 ZEOF(offset) 標頭。等待（重送 ZEOF）：
      - ZRINIT：記 `Done`，換下一個檔案。
      - ZRPOS(m)：`offset = m`，回 4。
      - ZSKIP：記 `Skipped`，換下一個檔案。
      - ZACK：忽略。
4. 全部檔案處理完：送 Hex ZFIN。等待 ZFIN（重送 ZFIN，最多 3 次；沒等到也不算失敗）。寫出 `b"OO"`。以 `Completed` 結束。

### 4.8 下載流程 `receive_files`（我方是接收端，遠端在跑 `sz`）

共用規則同 4.7（取消時另外呼叫 `sink.discard()`）。本機取消送出 `ABORT` 後，要把對方還在路上的資料流讀掉並丟棄，直到線路安靜 700 毫秒（上限 10 秒）；最後一個完整封包之後、且不含 ZDLE 的尾段視為對方的一般輸出，交還終端（V-22）。變數：`pos`（已寫入位元組數）、`sync`（是否接受資料）。

1. 寫出 Hex ZRINIT，`data = [0, 0, 0, CANFDX | CANOVIO | CANFC32]`。
2. **閒置狀態**，等待（重送 ZRINIT）：
   - ZRQINIT：`initial` 裡已有的 ZRQINIT（觸發偵測的那一個）不重複回應；**經由線路收到的 ZRQINIT 一律立刻回 ZRINIT**。原本「未滿 1 秒就忽略」的規則已廢除，原因見 V-21。
   - ZSINIT：其後的 Data 丟棄；回 Hex ZACK，`data = [1, 0, 0, 0]`。
   - ZFILE：等下一個 Token。是 `BadCrc`：回 Hex ZNAK，留在閒置。是 `Data`：依 4.6 解析；`sink.create` 成功則 `pos = 0`、`sync = false`、回 Hex ZRPOS(0)、進 3；失敗則回 Hex ZSKIP、記 `Failed`、留在閒置。
   - ZFIN：回 Hex ZFIN；接著最多等 1 秒，從原始輸入開頭吃掉最多 2 個 `b'O'`（遇到其他位元組就停，不吃）；以 `Completed` 結束。
   - ZCOMMAND：寫出 `ABORT`，以 `Failed("遠端要求執行指令，已拒絕")` 結束。**絕不執行任何遠端指令。**
   - 其他標頭：忽略。
3. **接收狀態**，等待（重送 ZRPOS(pos)）：
   - ZDATA(o)：`o == pos` 則 `sync = true`；否則 `sync = false` 並回 Hex ZRPOS(pos)。
   - `Data`：`sync` 為假則丟棄。為真則 `sink.write`（失敗：寫出 `ABORT`，`sink.discard()`，以 `Failed` 結束），`pos += 長度`；`end` 是 ZCRCQ 或 ZCRCW 則回 Hex ZACK(pos)；每 100 毫秒呼叫一次 `link.progress`。
   - `BadCrc`：`sync = false`，回 Hex ZRPOS(pos)。
   - ZEOF(o)：`o == pos` 則 `sink.finish()`、記 `Done`、回 Hex ZRINIT、回閒置狀態；否則回 Hex ZRPOS(pos)。
   - ZFILE：`sync = false`，回 Hex ZRPOS(pos)。
   - ZFIN：`sink.discard()`，回 Hex ZFIN，以 `Failed("遠端提前結束")` 結束。

### 4.9 `Detector` 規則

1. 工作緩衝 = 保留位元組 + 本次輸入。
2. 找第一個位置 `i`，使 `buf[i..]` 以 `* * 0x18 B` 開頭、其後有 14 個 hex 字元、CRC16 正確、且 `kind` 為 0 或 1。
3. 找到：`passthrough = buf[..i]`；若 `passthrough` 以 `b"rz\r"` 結尾則去掉這 3 個位元組；`hit.rest = buf[i..]`；`kind == 0` 是 `Download`，`kind == 1` 是 `Upload`；清空保留。
4. 沒找到：找出 `buf` 最長的結尾片段，其長度小於 18 且符合「前 2 個是 `*`、第 3 個是 `0x18`、第 4 個是 `B`、其後都是 hex 字元」的前綴樣式；該片段成為新的保留，其餘放進 `passthrough`。

### 4.10 黃金向量（由獨立的 Python 實作算出，測試必須逐位元組比對）

| 名稱 | 位元組（hex） |
|---|---|
| Hex ZRQINIT | `2a2a184230303030303030303030303030300d8a11` |
| Hex ZRINIT，ZF0=0x23（使用者截圖中的真實 lrzsz 輸出 `B0100000023be50`） | `2a2a184230313030303030303233626535300d8a11` |
| Hex ZRPOS(0) | `2a2a184230393030303030303030613837630d8a11` |
| Hex ZRPOS(0x12345) | `2a2a184230393435323330313030393630320d8a11` |
| Hex ZACK(0) | `2a2a184230333030303030303030656564320d8a` |
| Hex ZFIN | `2a2a184230383030303030303030303232640d8a` |
| Hex ZSKIP | `2a2a184230353030303030303030323335370d8a11` |
| Hex ZNAK | `2a2a184230363030303030303030636438350d8a11` |
| Bin32 ZFILE，data=[0,0,0,1] | `2a184304000000014b61a544` |
| Bin16 ZFILE，data=[0,0,0,1] | `2a184104000000019927` |
| Bin32 ZDATA(0) | `2a18430a00000000bcef928c` |
| Bin16 ZDATA(0) | `2a18410a0000000046ae` |
| Bin32 ZEOF(5) | `2a18430b050000003e362c86` |
| 資料 `b"hello"`，ZCRCE，CRC32 | `68656c6c6f186854308695` |
| 資料 `b"hello"`，ZCRCE，CRC16 | `68656c6c6f18686681` |
| 資料 `[18 11 13 0d 7f ff 90 41]`，ZCRCW，CRC32 | `185818511853184d7fff18d041186b745f3ec0` |
| 資料 `b"a.txt\x005 0 100644 0 1 5\x00"`，ZCRCW，CRC32 | `612e747874003520302031303036343420302031203500186b68de178b` |

所有向量的 `escape_all` 都是 `false`。

---

## 5. 版面規格

可操作的示意頁：`tmp/ui-mockup.html`（已被 git 忽略；見 ISSUE-04）。下列文字規格才是驗收依據。

### 5.1 共通

- 移除標題列（「串列埠助手」「Rust · egui」「MCP / WebView」「介面預覽」四個標籤）。
- 主分頁列放在視窗最上方，名稱依序為：`接收`、`多條指令`、`波形`、`收發檢視`、`SSH`、`終端`。`app.tab` 的編號 0–5 與意義不變。
- 字型、字級、配色、`item_spacing` 不變。
- 不使用字型可能沒有的符號。允許：ASCII、既有中文、`×`（U+00D7）、`·`（U+00B7）。狀態色點用 painter 畫圓，不用字元。

### 5.2 SSH 分頁（`app.tab == 4`）

```
[接收][多條指令][波形][收發檢視][SSH][終端]
[(●) root@vm-demo ×][(●) build-server ×][+]                      [重新連線]
┌ 終端，佔滿其餘空間 ───────────────────────────────────────────┐
└───────────────────────────────────────────────────────────────┘
root@vm-demo:22 · Ready · 132×40 · 接收 12.3 KB  發送 1.1 KB
```

- 不顯示串列埠連線列。
- 工作階段列：每個分頁 = 色點 + 可選取標籤 + `×` 小按鈕；最後是 `+` 按鈕。
  - 標籤文字：`profile.name` 去空白後非空且不等於 `SSH` 就用它，否則用 `user@host`。
  - 色點：Ready 綠 `(53,208,127)`；Failed 紅 `(241,76,76)`；Closed、Disconnected 灰 `(154,154,154)`；其餘狀態黃 `(229,192,80)`。
  - `×`：狀態不是 Closed／Failed 時呼叫 `workspace.cancel(id)`；否則呼叫 `workspace.remove(id)`。
  - `重新連線`：只在選取的分頁是 Closed 或 Failed 時出現，靠右。
  - 滑鼠停在工作階段列的提示文字：`複製：選取後 Ctrl+C；整頁：Ctrl+Shift+C；貼上：Ctrl+V`。
- `+`：切換 `workspace.form_open`。表單是標題為 `新增 SSH 連線` 的 `egui::Window`（不可摺疊、不可調整大小、有關閉鈕）。
  - 欄位由上而下：`已儲存`（下拉）、`主機` 與 `埠`（同一列）、`使用者`、`私鑰`（文字欄加 `選擇` 按鈕，提示文字 `留空使用密碼`）、`名稱`。底部靠右：`儲存設定`、`連線`。
  - 按 `連線` 且 `workspace.tabs.len()` 增加後，`form_open = false`。
  - 沒有任何分頁時 `form_open` 預設為 true；沒有分頁且表單被關閉時，終端區顯示一個 `新增 SSH 連線` 按鈕。
- 終端上方不再有狀態列、錯誤列、提示列。
- 底部狀態列（SSH 分頁專用內容）：`user@host:port · 狀態 · 欄×列 · 接收 X  發送 Y`（尺寸依慣例寫成欄×列，例如 `80×24`）。
  - `tab.error` 以紅字接在後面，附 `×` 可清除。`workspace.error` 同樣處理。
  - `tab.notice`（傳輸摘要）以一般字色接在後面。
  - 傳輸中改顯示 5.4 的進度列。

### 5.3 其他分頁（`app.tab != 4`）

```
[接收][多條指令][波形][收發檢視][SSH][終端]
[串列埠 v] [COM17][選] [115200][選] [開啟連線]            8N1 · 無流控 [進階]
```

- 連線列一列：`模式` 下拉（不顯示「模式」標籤）、埠文字欄加 `選` 選單鈕、鮑率文字欄加 `選` 選單鈕、開關按鈕（文字規則不變）。
  - 埠的 `選` 選單：每次**打開時**呼叫一次 `app.refresh_ports()`，列出 `app.ports`；點選後寫入 `settings.port` 並關閉選單。移除「重新整理」按鈕。
  - 鮑率的 `選` 選單：列出原本的 8 個常用值。
  - 非串列埠模式：位址欄位規則不變，仍在同一列。
- 靠右顯示摘要與 `進階` 切換鈕（`egui::Button::new(…).selected(app.advanced)`，看起來才像按鈕）。只在串列埠模式顯示。
  - 摘要格式：`{資料位元}{同位字母}{停止位元} · {流控}`。同位：None→N、Odd→O、Even→E、Mark→M、Space→S。停止位元：One→1、OnePointFive→1.5、Two→2。流控：None→`無流控`、XOnXOff→`XON/XOFF`、RequestToSend→`RTS/CTS`、RequestToSendXOnXOff→`RTS/CTS+XON/XOFF`。
- `app.advanced` 為真時多一列：資料位元、同位檢查、停止位元、流量控制、DTR、RTS（行為與啟用條件不變）。預設收合，不存入設定檔。
- 發送面板（分頁 0–3）：
  - 第一列：`發送` 粗體、`HEX`、`附加 CRLF`，靠右是切換鈕，文字為 `校驗：{目前校驗名稱}`，綁定 `app.checksum_open`。
  - 校驗列（附加校驗、起始位元組、排除尾端位元組、校驗結果）只在 `app.checksum_open || settings.checksum != 0` 時顯示。
  - `Ctrl + Enter 發送` 改成 `發送` 按鈕的滑鼠提示，不再佔一個標籤。
  - 面板 `default_size` 由 235 改為 190，`min_size` 由 180 改為 150。
- 終端分頁（`app.tab == 5`）：核取方塊文字改為 `互動終端`，原說明文字改成它的滑鼠提示。
- 底部狀態列內容不變；傳輸中在最後加上 5.4 的進度列。

### 5.4 傳輸進度列

```
上傳 2/3  release-notes.pdf  [=====     ] 45%  1.9 / 4.2 MB  1.2 MB/s  [取消]
```

- 方向文字：`上傳` 或 `下載`。`count == 0` 時不顯示 `/總數`。
- `total` 為 `None` 時不顯示進度條與百分比，只顯示已傳大小。
- 速度 = `bytes / started.elapsed()`。
- 邀請階段（`Offered`）顯示 `等待選擇檔案…` 或 `等待選擇資料夾…` 與 `取消`。
- `human()`：1024 進位，`B` 不帶小數，`KB`、`MB`、`GB` 帶一位小數。

### 5.5 摘要文字 `summary()`

| 情況 | 文字 |
|---|---|
| Completed，全部 Done | `已上傳 N 個檔案` 或 `已下載 N 個檔案` |
| Completed，有 Skipped 或 Failed | `已上傳 A 個，略過 B 個，失敗 C 個`（下載同理；為 0 的項目省略） |
| Cancelled | `傳輸已取消` |
| RemoteCancelled | `遠端取消了傳輸` |
| Failed(m) | `傳輸失敗：{m}` |

---

## 6. 項目清單

狀態欄只能填 TODO、IN_PROGRESS、READY_FOR_REVIEW、DONE、BLOCKED。

| ID | 狀態 | 前置 | 一句話目的 |
|---|---|---|---|
| P10-01 | DONE | — | 記錄開工前基線，確認既有驗證全數通過 |
| P10-02 | DONE | P10-01 | 讓版面可以用數字驗收（終端頂端座標） |
| P11-01 | DONE | P10-01 | 關閉 Nagle，消除按鍵延遲 |
| P11-02 | DONE | P11-01 | SSH 資料一到就喚醒 UI |
| P11-03 | DONE | P11-02 | 放寬每幀輪巡預算 |
| P11-04 | DONE | P10-01 | 終端繪製批次化 |
| P11-05 | DONE | P11-03 | 合併同一幀的鍵盤輸入 |
| P11-06 | DONE | P11-03 | 診斷快照節流與閒置降頻 |
| P12-01 | DONE | P10-02 | 移除標題列，主分頁列置頂並改名 |
| P12-02 | DONE | P12-01 | 串列埠連線列壓成一列加進階列 |
| P12-03 | DONE | P12-01 | 發送面板精簡 |
| P12-04 | DONE | P12-01 | SSH 工作階段列（色點、×、重新連線） |
| P12-05 | DONE | P12-04 | SSH 分頁底部狀態列 |
| P12-06 | DONE | P12-04 | 新增 SSH 連線視窗 |
| P12-07 | DONE | P12-02 至 P12-06 | 版面數字與截圖總驗收 |
| P13-01 | DONE | P10-01 | ZMODEM 常數、CRC、編碼 |
| P13-02 | DONE | P13-01 | ZMODEM 解析器 |
| P13-03 | DONE | P13-02、P13-04 | 啟動偵測器 |
| P13-04 | DONE | P13-01 | 共用型別、trait 與測試替身 |
| P13-05 | DONE | P13-04 | 檔案層與檔名淨化 |
| P13-06 | DONE | P13-02、P13-04 | 上傳引擎 |
| P13-07 | DONE | P13-02、P13-04 | 下載引擎 |
| P13-08 | DONE | P13-05、P13-06、P13-07 | 收送對接與錯誤注入測試 |
| P13-09 | DONE | P13-08 | 與真實 lrzsz 的獨立互通測試 |
| P14-01 | DONE | P13-04 | 工作階段契約擴充 |
| P14-02 | DONE | P14-01、P13-03、P13-08、P11-02 | SSH worker 接上偵測器與引擎 |
| P14-03 | DONE | P14-02 | Workspace 傳輸狀態 |
| P14-04 | DONE | P14-03、P12-05 | 選檔對話框與進度列 |
| P14-05 | DONE | P14-03 | SSH 傳輸整合測試 |
| P15-01 | DONE | P13-03、P13-08 | 串口 worker 接上偵測器與引擎 |
| P15-02 | DONE | P15-01、P14-04 | App 傳輸狀態與互斥 |
| P15-03 | DONE | P15-02 | 串口／TCP 傳輸端到端測試 |
| P16-01 | DONE | P14-05、P15-03、P12-07、P11-06 | 文件更新 |
| P16-02 | DONE | P16-01 | 全量驗證、建置、封裝 |
| P16-03 | DONE | P16-02 | 對真實 OpenSSH、PTY 與 GNU lrzsz 的自動化驗收（檢查表可自動化的部分） |
| P16-04 | TODO | P16-03 | 需要人與硬體的驗收：原生對話框與畫面觀感、實體串口、使用者自己的主機 |
| P19-01 | DONE | P12-05 | 驗證視窗的密碼欄按 Enter 即登入（使用者實測回報） |
| P19-02 | DONE | P11-04 | Tab、Esc、方向鍵與 Ctrl 組合鍵忠實送進終端，比照 PuTTY（使用者實測回報） |
| P19-03 | DONE | P19-02 | 滑鼠比照 PuTTY：選取即複製、雙擊選字、三擊選行、右鍵貼上（使用者實測回報） |
| P20-01 | DONE | 無 | 圖示：Windows 執行檔內嵌八種尺寸，小尺寸重畫 |
| P20-02 | DONE | 無 | Linux 可點選的桌面項目（根目錄 `tty-rs.desktop` 與應用程式選單註冊） |
| P20-03 | TODO | P20-02 | 在真實的 Linux 與 macOS 桌面上確認雙擊啟動與圖示顯示（需要使用者或 CI） |
| P17-01 | DONE | P13-08 | 內建 Rust 版 `rz`／`sz` 程式（`rzsz` 執行檔與主程式的 `--rz`／`--sz`） |
| P17-02 | DONE | P17-01 | 以真實程序與管線驗證內建 `rz`／`sz` |
| P17-03 | DONE | P17-02 | `rzsz` 納入建置、封裝與封裝測試 |
| P18-01 | DONE | P17-03 | `rzsz` 依慣例寫每日紀錄檔 |
| P18-02 | DONE | P15-02 | MCP 可即時查詢所有傳輸狀態與各程式的 log |
| P18-03 | DONE | P18-01、P18-02 | 慣例與 MCP 的部署驗證、文件 |

可平行的分支：P11、P12、P13 三條互不相依，可交給不同執行者；但同一個檔案同時只能有一個項目在改（`src/workspace_ui.rs`、`src/app.rs`、`src/ui.rs` 特別容易衝突，依 ID 順序排隊）。

---

### P10 基線

#### P10-01 記錄開工前基線

- **目的**：之後任何失敗都能分辨是「本來就壞」還是「這次改壞」。
- **檔案**：只新增 `tmp/verify/P10-01/` 底下的證據；`docs/ui-mockup.html`（從 `tmp/ui-mockup.html` 複製，見 ISSUE-04）。
- **作法**：
  1. `git status --short` 與 `git diff --stat` 存成 `git-status.txt`。
  2. 依序執行第 7 節的共用關卡，輸出各存一個檔。
  3. 執行 `bash build.sh`，再執行 `python test/ui-smoke.py bin/serial-assistant-rust.exe`。
- **不可做**：不修任何失敗；不改任何原始碼。
- **驗收**：
  - 四個共用關卡的結束碼都記錄在 `summary.txt`。
  - 任何一個不是 0：狀態改 BLOCKED，在第 9 節開 ISSUE 列出失敗的測試名稱，停止。
- **下游**：全部項目。

#### P10-02 版面可量測化

- **目的**：讓「終端上方剩幾列」變成一個可以用數字比較的值，不必靠肉眼。
- **檔案**：`src/terminal_view.rs`、`src/ui_check.rs`、`src/app.rs`、`src/workspace.rs`、`test/ui-smoke.py`。
- **作法**：
  1. `terminal_view::view` 配置好 `rect` 後執行 `ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("terminal-top"), rect.top()))`。
  2. `ui_check` 寫出的 JSON 加上 `"terminal_top"`（讀不到時為 `null`）與 `"tab"`。
  3. 新增命令列參數 `--check-ui-tab=N`（N 為 0–5，預設 5），決定 `--check-ui` 時 `app.tab` 的值。
  4. `Workspace` 新增 `pub fn fixture_tab(&mut self)`：建立一個 `Kind::Ssh`、沒有連線的分頁，終端內容寫入 `RENDER FIXTURE - NO CONNECTION`，並選取它。`--check-ui-tab=4` 時呼叫。
  5. `test/ui-smoke.py` 接受第二個參數（分頁編號，預設 5），把 `terminal_top` 印出來。
- **不可做**：不改任何版面。
- **驗收**：
  - `python test/ui-smoke.py bin/serial-assistant-rust.exe 4` 與 `… 5` 都通過，輸出含 `terminal_top=` 與數字。
  - 兩個數字記到 `tmp/verify/P10-02/1/baseline.txt`，並填進第 10 節。這兩個數字是 P12-07 的比較基準。
- **下游**：P12 全部。

---

### P11 速度

#### P11-01 關閉 Nagle

- **目的**：每個按鍵立刻送出，不被 TCP 的 Nagle 演算法延遲。
- **檔案**：`src/ssh_client.rs`。
- **作法**：`client::Config` 的初始化加上 `nodelay: true`。
- **驗收**：
  - `rg -n "nodelay: true" src/ssh_client.rs` 剛好 1 筆。
  - 共用關卡通過。
- **下游**：P11-02。

#### P11-02 資料到就喚醒 UI

- **目的**：遠端回顯不必等下一次 25 毫秒定時重繪才顯示。
- **檔案**：`src/ssh_client.rs`、`src/workspace.rs`、`src/app.rs`、`test/ssh_integration.rs`。
- **作法**：
  1. 依 3.6 新增 `Wake` 與 `start_with`；`start` 改為呼叫 `start_with` 並傳入空函式。
  2. 新增私有結構 `Outbox { events: mpsc::Sender<Notice>, wake: Wake }`，提供 `async fn send(&self, notice: Notice) -> Result<(), ()>`：送出成功後呼叫 `wake()`。`emit`、`prompt`、結束通知、`Handler` 全部改用它。
  3. `Workspace` 新增 `pub wake: Option<Wake>`（預設 `None`）；`connect` 與 `reconnect` 改呼叫 `start_with`，沒有 `wake` 時傳空函式。
  4. `App::new` 建立 `workspace` 後設定 `wake = Some(Arc::new(move || ctx.request_repaint()))`，`ctx` 是 `cc.egui_ctx.clone()`。
- **不可做**：不讓 lib crate 的 `ssh_client` 引用 egui；不改 9 個既有測試呼叫點的參數。
- **驗收**：
  - 新測試 `ssh_integration_wake_called_for_every_notice`：以計數用的 `Wake` 呼叫 `start_with`，完成登入到 Ready；斷言「收到的 Notice 數 ≤ wake 被呼叫的次數」。
  - `rg -n "ssh_client::start\(" test` 仍是 9 筆且內容未變。
  - 共用關卡通過。
- **下游**：P11-03、P14-02。

#### P11-03 輪巡預算

- **目的**：`cat` 大檔時每幀能消化的資料量從 32 KiB 提高到 256 KiB。
- **檔案**：`src/workspace.rs`、`src/app.rs`、`src/app_tests.rs`。
- **作法**：
  1. `src/workspace.rs` 新增常數：`POLL_NOTICES = 64`、`POLL_BYTES = 256 * 1024`。`Workspace` 新增 `pub poll_time: Duration`，預設 4 毫秒（做成欄位是為了讓測試不受機器速度影響）。
  2. `Workspace::poll` 改為回傳 `bool`。每個分頁各自計算：處理則數、`Received` 累計位元組、經過時間。每個分頁每次呼叫**至少處理 1 則**；之後任一項達到上限就停止該分頁。有任何分頁是因為預算用完而停止則回傳 `true`。
  3. `App::poll` 的 worker 事件迴圈套用相同三個上限（時間用 `workspace.poll_time`），並回傳 `bool`。
  4. `App::logic`：任一個 `poll` 回傳 `true` 就呼叫 `ctx.request_repaint()`。
- **不可做**：不改通道容量（128、64、16）；不丟棄任何事件。
- **驗收**：
  - 新測試 `app_e2e_poll_budget_drains_flood`：`poll_time` 設為 1 秒；連上測試 server、送 `flood`、等 300 毫秒，然後**只呼叫一次** `app.workspace.poll()`；斷言該工作階段 `received` 的增加量 ≥ 200 000 且 ≤ 262 144 + 8192，且回傳值為 `true`。接著持續輪巡，3 MiB 必須在 5 秒內收完。
  - 新測試 `app_e2e_poll_always_makes_progress`：`poll_time` 設為 0，同樣的洪水資料下單次 `poll()` 的 `received` 增加量 > 0。
  - 既有測試 `ssh_integration_full_receive_queue_does_not_block_cancellation` 仍通過。
  - 共用關卡通過。
- **下游**：P11-05、P11-06。

#### P11-04 終端繪製批次化

- **目的**：一幀的繪製圖形數從數千個降到數十個。
- **檔案**：`src/terminal_view.rs`。
- **作法**（只改 `view()` 內「逐格繪製」那一段，簽章與輸入處理不動）：
  1. 每列由左至右掃描，跳過 `is_wide_continuation()` 的格子。
  2. 每格算出最終 `fg`、`bg`（含反白與選取，規則同現在）。
  3. **底色**：把連續且 `bg` 相同、且 `bg` 不等於預設底色 `(12,18,27)` 的格子合併，畫一個矩形。預設底色不畫。
  4. **文字**：格子分三類。
     - 空白：內容為空或一個空白字元。
     - ASCII：內容剛好是一個 `0x21`–`0x7E` 的字元，且不是寬字元。
     - 其他：寬字元、組合字、非 ASCII。
  5. 把連續且 `fg`、粗體、斜體、底線都相同的「ASCII 或空白」格子合併成一個字串（空白格補一個空白字元），在 `起始欄 × cell_width` 畫一次。字串全是空白且沒有底線就不畫。
  6. 「其他」類維持現在的逐格畫法。
  7. 粗體仍用位移 0.4 再畫一次；底線改為每個合併段畫一條。
- **不可做**：不改 `view()` 簽章、`Output`、鍵盤與選取邏輯、顏色表。
- **驗收**：
  - 新測試 `terminal_view_batches_ascii_runs`：24×80 終端填滿同色的 `x`，`ctx.run_ui` 後 `shapes.len() ≤ 60`。
  - 新測試 `terminal_view_keeps_grid_for_wide_cells`：寫入 `ab中文cd`，檢查輸出圖形中的文字位置：`ab` 在第 0 欄、`中` 在第 2 欄、`文` 在第 4 欄、`cd` 在第 6 欄（x 座標與 `欄 × cell_width` 的差 < 0.5）。
  - 新測試 `terminal_view_run_width_matches_grid`：80 個 `M` 的合併段，galley 寬度與 `80 × cell_width` 的差 < 0.5。這個測試失敗時，把合併段長度上限設為 16 格再試，並在第 9 節開 ISSUE 記錄。
  - 既有測試 `terminal_view_focus_key_once_ime_once_and_disabled_secret_isolation` 通過。
  - `python test/ui-smoke.py bin/serial-assistant-rust.exe 5` 通過，截圖中 `RENDER FIXTURE`、中文、紅藍粗體字都看得到。
- **下游**：P12-07。

#### P11-05 合併同一幀的輸入

- **目的**：一幀內的多個按鍵合成一個 SSH 封包。
- **檔案**：`src/workspace_ui.rs`。
- **作法**：`ssh()` 結尾把 `output.input` 的所有片段依序串成一個 `Vec<u8>`，非空才呼叫一次 `workspace.send_selected`。
- **驗收**：
  - `rg -n "send_selected" src/workspace_ui.rs` 剛好 1 筆，且不在 `for` 迴圈內。
  - 既有 `app_e2e_two_ssh_sessions_with_raw_and_private_diagnostics` 通過。
- **下游**：無。

#### P11-06 快照節流與閒置降頻

- **目的**：不再每幀重建整份 MCP 快照；沒有串列埠活動時降低重繪頻率。
- **檔案**：`src/app.rs`、`src/app_tests.rs`。
- **作法**：
  1. 新增自由函式 `fn due(last: &mut Instant, now: Instant, period: Duration) -> bool`：`now - *last >= period` 時把 `*last` 設為 `now` 並回傳 `true`。
  2. `App` 新增 `last_publish: Instant`。`logic()` 中 `show`、`shutdown` 兩個旗標仍每幀檢查；組快照與 `monitor.publish` 只在 `due(…, 200 毫秒)` 時執行。
  3. 新增 `fn repaint_interval(&self) -> Duration`：`worker`、`schedule` 任一存在、或 `file_sending`、或 `ui_check` 存在時回傳 25 毫秒，否則 100 毫秒。`logic()` 結尾改用它。
- **驗收**：
  - 新測試 `app_due_throttles`：同一個 `last` 連續呼叫，間隔不足回 `false`，足夠回 `true`。
  - 新測試 `app_repaint_interval_follows_activity`：預覽模式的 `App` 無 worker 時是 100 毫秒；`toggle_port()` 後是 25 毫秒。
  - `python test/deploy-smoke.py` 的既有檢查仍通過（它依賴 `updated_at`）。
- **下游**：P16-01。

---

### P12 介面精簡

所有 P12 項目的共同驗收：`python test/ui-smoke.py bin/serial-assistant-rust.exe <分頁>` 通過，並把截圖 `tmp/ui-check-*.png` 複製到證據資料夾，逐條對照第 5 節。

#### P12-01 標題列與主分頁列

- **目的**：拿掉沒有資訊的一列，讓主分頁列成為視窗第一列。
- **檔案**：`src/ui.rs`。
- **作法**：依 5.1。新增 `egui::Panel::top("tabs")` 放主分頁列（在 `"connection"` 面板之前）；`CentralPanel` 內原本的分頁列與其下的分隔線移除。「模式」下拉暫時移到連線列的第一個位置。
- **驗收**：
  - `rg -n "串列埠助手|MCP / WebView|Rust · egui" src/ui.rs` 0 筆。
  - 截圖第一列是六個分頁，名稱與 5.1 完全相同。
  - 共用關卡通過。
- **下游**：P12-02 至 P12-04。

#### P12-02 連線列與進階列

- **目的**：串列埠設定從三列變一列，少用的選項收起來。
- **檔案**：新增 `src/connection_ui.rs`；修改 `src/ui.rs`、`src/main.rs`、`src/app.rs`。
- **作法**：
  1. 把 `ui.rs` 中 `"connection"` 面板的內容搬到 `connection_ui::show(app, ui)`，依 5.3 改寫。
  2. `app.tab == 4` 時不呼叫它（面板不建立）。
  3. `選` 選單用 `ui.menu_button("選", |ui| …)`。開啟偵測：`App` 新增 `ports_menu_open: bool`；閉包執行且該值為 `false` 時呼叫 `refresh_ports()` 並設為 `true`；`menu_button` 回傳的 `inner` 為 `None` 時設回 `false`。點選項目後呼叫 `ui.close()`。
  4. 新增 `pub fn summary(settings: &Settings) -> String`，格式依 5.3。
  5. `App` 新增 `pub advanced: bool`，預設 `false`。
- **不可做**：不改 `Settings` 的欄位與序列化；不改 DTR／RTS 的送出時機與啟用條件。
- **驗收**：
  - 新測試 `connection_summary_formats`：`8/None/One/None` → `8N1 · 無流控`；`7/Even/Two/RequestToSend` → `7E2 · RTS/CTS`；`8/Odd/OnePointFive/XOnXOff` → `8O1.5 · XON/XOFF`。
  - `rg -n "重新整理|\"常用\"|\"選擇\"" src/ui.rs src/connection_ui.rs` 0 筆。
  - 分頁 0 的截圖：主分頁列下方只有一列連線設定，右側看得到 `8N1 · 無流控` 與 `進階`。
  - 共用關卡通過。
- **下游**：P12-07。

#### P12-03 發送面板

- **目的**：發送區少一列，校驗設定用到才出現。
- **檔案**：`src/ui.rs`、`src/app.rs`。
- **作法**：依 5.3 的「發送面板」。`App` 新增 `pub checksum_open: bool`。
- **不可做**：不改發送、排程、檔案發送的邏輯。
- **驗收**：
  - `rg -n "Ctrl \+ Enter 發送" src/ui.rs` 0 筆；`rg -n "on_hover_text\(\"Ctrl \+ Enter\"\)" src/ui.rs` 1 筆。
  - 分頁 0 的截圖：`settings.checksum == 0` 時看不到「起始位元組」。
  - 既有 `raw_regression_real_worker_counts_once_query_reply_and_codec_separation` 通過（它設定 `checksum = 1`）。
- **下游**：P12-07。

#### P12-04 SSH 工作階段列

- **目的**：分頁、狀態、關閉、重新連線合成一列。
- **檔案**：`src/workspace_ui.rs`、`src/workspace.rs`。
- **作法**：依 5.2。新增兩個可測試的純函式（放 `src/workspace_ui.rs`）：
  - `pub fn tab_title(profile: &Profile) -> String`
  - `pub fn state_color(state: State) -> egui::Color32`
  
  `Workspace` 新增 `pub form_open: bool`（預設 `true`）；`fixture_tab()` 內把它設為 `false`。這個項目先讓 `+` 切換 `form_open`，並在 `form_open` 為真時把**既有**表單畫在工作階段列下方；改成視窗是 P12-06 的事。
- **不可做**：不改 `Workspace::connect／cancel／remove／reconnect` 的邏輯。
- **驗收**：
  - 新測試 `ssh_tab_title_prefers_custom_name`：name=`SSH`、user=`root`、host=`h` → `root@h`；name=`  ` → `root@h`；name=`build` → `build`。
  - 新測試 `ssh_state_color_table`：十種 `State` 各自對應 5.2 的顏色。
  - `rg -n "關閉連線|移除此分頁|複製：選取後" src/workspace_ui.rs`：`關閉連線` 與 `移除此分頁` 0 筆；`複製：選取後` 剛好 1 筆且在 `on_hover_text` 內。
  - 既有四個 `app_e2e_*`、`raw_regression_*` 測試通過。
- **下游**：P12-05、P12-06。

#### P12-05 SSH 分頁底部狀態列

- **目的**：狀態與錯誤不再佔用終端上方的空間。
- **檔案**：`src/ui.rs`、`src/workspace_ui.rs`。
- **作法**：依 5.2 的「底部狀態列」。新增 `pub fn status(workspace: &mut Workspace, ui: &mut Ui)`；`ui.rs` 的 `"status"` 面板在 `app.tab == 4` 時改呼叫它。移除終端上方的狀態列與兩處錯誤顯示。流量數字先用 `format!("{} B", n)`；P14-04 會換成 `human()`。
- **驗收**：
  - `workspace_ui::ssh` 內在 `terminal_view::view` 之前不再有 `colored_label`：`rg -n "colored_label" src/workspace_ui.rs` 的結果都在 `status` 函式內。
  - 分頁 4 的截圖：底部一列，含 `RENDER FIXTURE` 分頁的狀態與 `80×24` 之類的尺寸。
- **下游**：P12-07、P14-04。

#### P12-06 新增 SSH 連線視窗

- **目的**：三列表單不再常駐。
- **檔案**：新增 `src/ssh_form.rs`；修改 `src/workspace_ui.rs`、`src/main.rs`。
- **作法**：依 5.2 的 `+` 規則。把表單搬到 `ssh_form::show(workspace: &mut Workspace, ctx: &egui::Context)`，用 `egui::Window::new("新增 SSH 連線").collapsible(false).resizable(false).open(&mut open)`。
- **不可做**：不改 `Profile`、`save()`、`validate()`。
- **驗收**：
  - `rg -n "OpenSSH 私鑰|已儲存設定|新建 SSH 連線" src` 0 筆。
  - 新測試 `ssh_form_closes_after_connect`（放 `src/app_tests.rs`）：`form_open = true`，設定草稿指向測試 server，呼叫與 `連線` 按鈕相同的函式後 `form_open == false` 且 `tabs.len() == 1`。
  - 分頁 4 的截圖（`fixture_tab` 存在時）：看不到表單視窗。
- **下游**：P12-07。

#### P12-07 版面總驗收

- **目的**：用數字證明版面目標達成。
- **檔案**：`src/workspace_ui.rs`（終端分頁的核取方塊文字，依 5.3）；其餘只產生證據。
- **驗收**：
  - 分頁 4：`terminal_top ≤ 120`，且比 P10-02 的基準少至少 180。
  - 分頁 5：`terminal_top ≤ 170`，且比 P10-02 的基準少至少 60。
  - 分頁 0、4、5 的截圖逐條對照 5.1–5.3，把每一條的結果（符合或不符合）寫進 `tmp/verify/P12-07/1/checklist.txt`。有任何一條不符合就不能送審。
  - 數字達不到：不要為了過關去改字級或間距；開 ISSUE 回報實測值。
- **下游**：P16-01。

---

### P13 ZMODEM 核心

#### P13-01 常數、CRC、編碼

- **目的**：能產生與真實 lrzsz 逐位元組相同的封包。
- **檔案**：新增 `src/zmodem.rs`；修改 `src/lib.rs`（加 `pub mod zmodem;`）。
- **作法**：實作 3.1 中 `Parser` 以外的全部，規則依 4.1–4.4。`Parser` 先放空殼（`step` 回傳 `(input.len(), None)`）。
- **驗收**：
  - 新測試 `zmodem_crc_check_values`：4.1 的兩個檢查值。
  - 新測試 `zmodem_golden_vectors`：4.10 的 17 個向量全部逐位元組相等。
  - 新測試 `zmodem_escape_all_escapes_controls`：`escape_all = true` 時 0x00–0x1F、0x80–0x9F 的每個位元組都輸出成 2 位元組，`0x7F` 輸出 `18 6c`，`0xFF` 輸出 `18 6d`。
  - 共用關卡通過。
- **下游**：P13-02、P13-04。

#### P13-02 解析器

- **目的**：能從任意切割的位元組流還原封包，並對壞資料安全。
- **檔案**：`src/zmodem.rs`。
- **作法**：依 4.2、4.5 實作 `Parser::step`。
- **驗收**：
  - 新測試 `zmodem_parser_round_trips_all_encodings`：三種編碼 × 20 種 `kind` 的標頭，編碼後解析得到相同的 `Header` 與 `Encoding`。
  - 新測試 `zmodem_parser_data_all_byte_values`：內容為 0–255 全部位元組，`wide` 真假各一次、四種 `end` 各一次，解析後內容相同。
  - 新測試 `zmodem_parser_split_at_every_point`：一段「Bin32 ZFILE + 資料 + Hex ZRPOS + Bin32 ZDATA + 兩個資料子封包」的位元組流，在每一個切點切成兩段餵入，Token 序列與一次餵入完全相同。
  - 新測試 `zmodem_parser_rejects_corruption`：翻轉資料子封包中任一個位元，結果不得出現內容錯誤的 `Token::Data`（只能是 `BadCrc` 或沒有 Token）。
  - 新測試 `zmodem_parser_cancel_and_noise`：5 個 `0x18` 產生 `Cancel`；4 個不產生；標頭前後的雜訊文字與 `0x11` 不影響結果。
  - 新測試 `zmodem_parser_payload_limit`：8192 位元組通過；8193 位元組產生 `BadCrc`。
  - 新測試 `zmodem_parser_never_panics`：用 `rand` 產生 200 組、每組 4096 個隨機位元組餵入，不得 panic。
- **下游**：P13-03、P13-06、P13-07。

#### P13-03 啟動偵測器

- **目的**：分辨「遠端開始 rz／sz」與一般終端輸出，而且不把半截標頭畫到螢幕上。
- **檔案**：新增 `src/zmodem_detect.rs`；修改 `src/lib.rs`。
- **作法**：依 3.2 與 4.9。
- **驗收**：
  - 新測試 `detect_real_lrzsz_headers`：`b"rz waiting to receive.\r\n"` 接 Hex ZRINIT 向量 → `passthrough` 是前面的文字、`direction == Upload`、`rest` 以 `**\x18B01` 開頭。`b"rz\r"` 接 Hex ZRQINIT 向量 → `passthrough` 為空、`direction == Download`。
  - 新測試 `detect_split_at_every_point`：上述兩段輸入在每個切點切兩段，結果的 `passthrough` 串接與 `hit` 都與一次餵入相同。
  - 新測試 `detect_ignores_bad_crc_and_other_kinds`：CRC 錯一個字元、`kind` 為 09 的合法 Hex 標頭，都不產生 `hit`，且所有位元組最後都從 `passthrough` 或 `flush()` 原樣交出。
  - 新測試 `detect_holds_and_flushes_partial`：輸入 `b"abc*"` → `passthrough == b"abc"`、`pending() == true`、`flush() == b"*"`、之後 `pending() == false`。
  - 新測試 `detect_plain_text_passes_unchanged`：10 KiB 不含 `*` 的隨機位元組，`passthrough` 與輸入相同。
- **下游**：P14-02、P15-01。

#### P13-04 共用型別、trait 與測試替身

- **目的**：讓引擎、檔案層、橋接層可以各自開發與測試。
- **檔案**：新增 `src/zmodem_transfer.rs`、`test/support/zmodem.rs`；修改 `src/lib.rs`。
- **作法**：
  1. `src/zmodem_transfer.rs`：3.3 的全部型別與 trait，包含 `Stop` 與 `Wire`。`Wire` 的檔內單元測試：
     - `wire_reads_initial_first`：`initial` 放一個 Hex ZRINIT，`next` 不必讀 link 就拿到它。
     - `wire_times_out_and_cancels`：link 無資料時 `next(50 毫秒)` 回 `Timeout`；`cancelled()` 為真時回 `Cancelled`；餵入 5 個 `0x18` 回 `RemoteCancelled`。
     - `wire_skip_oo_and_leftover`：緩衝為 `b"OO$ "` → `skip_oo` 後 `finish()` 的 leftover 是 `b"$ "`；緩衝為 `b"Ox"` → leftover 是 `b"x"`。
     - `wire_counts_exclude_leftover`：`wire_in` 等於讀入總數減去 leftover 長度。
  2. `test/support/zmodem.rs` 提供：
     - `QueueLink`：欄位 `input: std::sync::mpsc::Receiver<Vec<u8>>`、`output: Box<dyn FnMut(&[u8]) -> std::io::Result<()> + Send>`、`cancel: Arc<AtomicBool>`、`progress: Arc<Mutex<Vec<Progress>>>`；實作 `Link`。
     - `pub fn pipe() -> (QueueLink, QueueLink)`：兩端互通。
     - `pub fn pipe_with(fault: impl FnMut(Vec<u8>) -> Vec<Vec<u8>> + Send + 'static) -> (QueueLink, QueueLink)`：A 往 B 的每次寫入先經過 `fault`（可切碎、改位元、丟棄）。
     - `MemorySource`（`Vec<(String, Vec<u8>)>`）與 `MemorySink`（`Arc<Mutex<Vec<(String, Vec<u8>)>>>`，另有 `fail_create: bool`）。
- **驗收**：
  - 新測試 `zmodem_support_pipe_round_trip`（放 `test/zmodem_loopback.rs`，並在 `Cargo.toml` 加對應 `[[test]]`）：A 寫入、B 讀到相同位元組；`timeout` 為 0 且無資料時 `read` 立即回 `Ok(0)`；對端 drop 後 `read` 回 `Err`。
  - 共用關卡通過。
- **下游**：P13-03、P13-05 至 P13-08、P14-01。

#### P13-05 檔案層與檔名淨化

- **目的**：遠端給的檔名絕對不能把檔案寫到使用者選的資料夾之外，也不能覆寫既有檔案。
- **檔案**：新增 `src/zmodem_files.rs`；修改 `src/lib.rs`。
- **作法**：
  1. `sanitize(name)`，依序：
     1. 把 `\` 換成 `/`，取最後一個 `/` 之後的部分。
     2. 刪除控制字元（< 0x20 與 0x7F）以及 `< > : " | ? *`。
     3. 去掉結尾的空白與 `.`。
     4. 結果為空：回傳 `download`。
     5. 第一個 `.` 之前的部分轉大寫後屬於 `CON PRN AUX NUL COM1`–`COM9 LPT1`–`LPT9`：前面加 `_`。
     6. 超過 200 個字元：截到 200 個字元。
  2. `unique_path(dir, name)`：`dir/name` 與 `dir/name.part` 都不存在就回傳 `dir/name`；否則依序試 `主檔名 (1).副檔名` 到 `(9999)`（副檔名以最後一個 `.` 為界；沒有副檔名就是 `name (1)`）。
  3. `DiskSink::create`：`unique_path(dir, sanitize(name))` 得最終路徑；以 `create_new(true)` 開啟「最終路徑加 `.part`」。
  4. `DiskSink::finish`：flush、關檔、`rename` 成最終路徑、記入 `saved`。`discard` 與 `Drop`：關檔並刪除 `.part`。
  5. `DiskSource::open`：必須是一般檔案；`FileInfo.name` 取檔名（`to_string_lossy`）。`read`：seek 到 `offset` 再讀。
- **不可做**：不建立子資料夾；不跟隨遠端提供的路徑；不覆寫；不寫 log。
- **驗收**：
  - 新測試 `files_sanitize_table`：

    | 輸入 | 輸出 |
    |---|---|
    | `../../etc/passwd` | `passwd` |
    | `C:\Users\x\a.txt` | `a.txt` |
    | `C:evil.txt` | `Cevil.txt` |
    | `CON` | `_CON` |
    | `con.txt` | `_con.txt` |
    | `..` | `download` |
    | （空字串） | `download` |
    | `a<b>|?.txt` | `ab.txt` |
    | `name. . ` | `name` |
    | `dir/` | `download` |

  - 新測試 `files_unique_path_never_overwrites`：資料夾已有 `a.txt` 與 `a (1).txt` → 回傳 `a (2).txt`；已有 `b.part` → `b` 不可用。
  - 新測試 `files_sink_part_then_rename_and_discard`：`finish` 前只有 `.part`；`finish` 後只有最終檔且內容正確；`discard` 或 drop 後資料夾是空的。
  - 新測試 `files_sink_stays_inside_dir`：以 `../x`、絕對路徑、`C:\x` 當檔名呼叫 `create` 與 `finish`，`saved()` 的每個路徑的 `parent()` 都等於指定資料夾。
  - 新測試 `files_source_reads_by_offset`。
  - 測試用資料夾一律建在 `tmp/` 底下並在結束時刪除。
- **下游**：P13-08、P14-02、P15-01。

#### P13-06 上傳引擎

- **目的**：對著 `rz` 把檔案送出去。
- **檔案**：新增 `src/zmodem_send.rs`；修改 `src/lib.rs`。
- **作法**：逐步照 4.7 實作，不要自行調整順序。所有收送都經由 P13-04 的 `Wire`，不要另寫解析或計數。
- **驗收**（`test/zmodem_loopback.rs`；接收端由測試手寫腳本回應，不依賴 P13-07）：
  - `send_single_file_wire_format`：`initial` 為 Hex ZRINIT 向量，來源是 `a.txt` 內容 `hello`、修改時間 `None`。腳本依序回 ZRPOS(0)、ZRINIT、ZFIN。斷言送出的**全部**位元組等於下列向量依序串接：Bin32 ZFILE、檔案資訊子封包（4.10 最後一個）、Bin32 ZDATA(0)、`hello` 的 CRC32 ZCRCE 子封包、Bin32 ZEOF(5)、Hex ZFIN、`OO`（`4f4f`）。
  - `send_uses_crc16_without_canfc32`：ZRINIT 的 ZF0 不含 CANFC32 時，標頭用 Bin16、子封包用 CRC16。
  - `send_honours_zrpos_and_zskip`：第一個檔案回 ZSKIP → `Skipped`；第二個檔案回 ZRPOS(3) → 資料從第 3 個位元組開始。
  - `send_times_out`：`Timing { frame: 50 毫秒, retries: 2 }`，對端不回應 → `Failed`，且總時間小於 2 秒。
  - `send_local_cancel_writes_abort`：傳輸中把 `cancel` 設為真 → 結果 `Cancelled`，送出的最後 16 位元組等於 `ABORT`。
- **下游**：P13-08。

#### P13-07 下載引擎

- **目的**：對著 `sz` 把檔案收下來。
- **檔案**：新增 `src/zmodem_receive.rs`；修改 `src/lib.rs`。
- **作法**：逐步照 4.8 實作。
- **驗收**（`test/zmodem_loopback.rs`；傳送端由測試手寫腳本，不依賴 P13-06）：
  - `receive_single_file_wire_format`：腳本送 Hex ZRQINIT、Bin32 ZFILE 與檔案資訊、Bin32 ZDATA(0)、`hello` 的 ZCRCE 子封包、Bin32 ZEOF(5)、Hex ZFIN、`OO`。斷言我方依序送出：Hex ZRINIT 向量、Hex ZRPOS(0) 向量、Hex ZRINIT 向量、Hex ZFIN 向量；`MemorySink` 得到 `("a.txt", b"hello")`；`leftover` 為空。
  - `receive_leftover_after_oo`：`OO` 後面接 `b"$ "` → `leftover == b"$ "`。
  - `receive_bad_crc_requests_resend`：第一個子封包壞掉 → 我方送出 ZRPOS(0)；腳本重送後檔案內容正確。
  - `receive_acks_zcrcq_and_zcrcw`：兩種 `end` 都收到位移正確的 ZACK。
  - `receive_refuses_zcommand`：收到 ZCOMMAND → 送出 `ABORT`，結果 `Failed`，Sink 沒有被呼叫。
  - `receive_create_failure_sends_zskip`：`fail_create = true` → 送出 Hex ZSKIP 向量，結果清單有一筆 `Failed`。
  - `receive_remote_cancel_discards`：傳到一半收到 5 個 `0x18` → `RemoteCancelled`，Sink 內沒有殘留檔案。
- **下游**：P13-08。

#### P13-08 收送對接與錯誤注入

- **目的**：證明兩個引擎加上檔案層在壞線路上仍能把檔案完整送達。
- **檔案**：`test/zmodem_loopback.rs`（超過 900 行就拆出 `test/zmodem_faults.rs` 並加 `[[test]]`）。
- **作法**：兩條執行緒，一邊 `send_files(announce = true)`，一邊 `receive_files`，以 `pipe()` 或 `pipe_with()` 連接。
- **驗收**：
  - `loopback_many_files`：空檔、1 位元組、1023、1024、1025 位元組、內容為 0–255 重複的 70 000 位元組、3 MiB 隨機內容。全部 `Done` 且內容逐位元組相同。
  - `loopback_random_fragmentation`：`fault` 把每次寫入切成 1–7 位元組的隨機片段，結果相同。
  - `loopback_bit_flips_recover`：`fault` 每 50 000 位元組翻轉一個位元，3 MiB 檔案仍完整送達。
  - `loopback_dropped_bytes_recover`：`fault` 每 80 000 位元組丟掉一個位元組，檔案仍完整送達（`Timing.frame` 設 200 毫秒）。
  - `loopback_disk_files`：以 `DiskSource`、`DiskSink` 在 `tmp/` 底下兩個資料夾之間傳 3 個檔案，內容相同且沒有 `.part` 殘留。
  - `loopback_cancel_either_side`：送端取消與收端取消各一次，兩端都在 3 秒內結束，收端沒有殘留檔案。
  - `loopback_wire_counts_match`：一端的 `wire_out` 等於另一端的 `wire_in`（無錯誤注入時）。
  - 整個測試檔在 60 秒內跑完。
- **下游**：P13-09、P14-02、P15-01。

#### P13-09 與真實 lrzsz 的獨立互通

- **目的**：兩端都是自己寫的程式不能證明相容；必須對真正的 `rz`／`sz`。
- **檔案**：新增 `test/zmodem_lrzsz.rs`；修改 `Cargo.toml`（`[[test]]`）、`.github/workflows/build.yml`（apt 清單加 `lrzsz`，並加一步執行這個測試）。
- **作法**：測試一律標 `#[ignore]`。以 `std::process::Command` 啟動 `sz <檔案>` 或 `rz`（工作目錄設為暫存資料夾），把子程序的 stdin／stdout 包成 `Link`。
- **驗收**：
  - 在有 lrzsz 的環境執行 `cargo test --locked --features webview --test zmodem_lrzsz -- --ignored --nocapture`：
    - `lrzsz_sz_to_receive_files`：收到的檔案與來源的位元組相同（1 位元組、70 000 位元組、3 MiB 三種）。
    - `lrzsz_send_files_to_rz`：`rz` 寫出的檔案與來源相同。
  - 環境沒有 lrzsz：**狀態填 BLOCKED，不得標 DONE**，並在第 10 節記錄 `which rz sz` 的輸出。
  - lrzsz 在 pipe 下不運作：改用 `script -qfc` 或 `socat` 提供 pty，並在第 9 節開 ISSUE 記錄作法。
- **下游**：P16-03。

---

### P14 SSH 整合

#### P14-01 工作階段契約擴充

- **目的**：讓傳輸命令與流量計數走既有的狀態檢查。
- **檔案**：`src/session.rs`、`src/ssh_client.rs`、`test/session_contract.rs`。
- **作法**：依 3.5。
- **不可做**：不得以 `{:?}` 把 `Command` 寫進 log 或錯誤訊息（它現在帶有檔案路徑）。
- **驗收**：
  - 新測試 `session_contract_transfer_commands`：Ready 的 SSH 與 Serial 都接受三個新命令；Udp 回 `Unsupported`；非 Ready 回 `NotReady`；空清單與 65 個檔案回 `Unsupported`。
  - 新測試 `session_contract_counted_adds_once`：`Counted { received: 5, sent: 7 }` 後 `received == 5`、`sent == 7`；過期 generation 回 `StaleGeneration`；非 Ready 回 `NotReady`。
  - `ssh_client::run` 的命令 `match` 補上明確分支：收到三個新命令時**忽略**。注意該 `match` 結尾原本有 `_ => return Err(…)`，不補分支的話新命令會讓連線直接結束。
  - `rg -n "Command::(Upload|Download|CancelTransfer)" src/ssh_client.rs` 至少 1 筆。
- **下游**：P14-02。

#### P14-02 SSH worker 接上偵測器與引擎

- **目的**：SSH 連線收到 rz／sz 啟動訊號時改走檔案傳輸，結束後回到終端。
- **檔案**：新增 `src/ssh_transfer.rs`；修改 `src/ssh_client.rs`、`src/lib.rs`。
- **作法**：
  1. `ssh_transfer::spawn` 依 3.6。內部以 `tokio::runtime::Handle::current()` 取得 handle，再 `spawn_blocking`。橋接用的 `Link`：
     - `read`：內部緩衝有資料就先給；否則 `timeout` 為 0 用 `try_recv`，不為 0 用 `handle.block_on(tokio::time::timeout(timeout, rx.recv()))`。通道關閉回 `Err(BrokenPipe)`。
     - `write`：`tx.blocking_send(data.to_vec())`，失敗回 `Err(BrokenPipe)`。
     - `cancelled`：讀 `AtomicBool`。
     - `progress`：呼叫傳入的閉包。
     - `Upload` 用 `DiskSource` 呼叫 `send_files(…, announce = false, Timing::default())`；`Download` 用 `DiskSink` 呼叫 `receive_files`。
  2. `ssh_client::run` 的主迴圈加入模式：

     ```
     enum Mode { Terminal, Offered { hit: Hit, deadline: Instant }, Transferring(Running) }
     ```

     - **Terminal**：收到資料先 `detector.feed`。`passthrough` 照原本方式切 8192 送 `Received`。有 `hit`：送 `Notice::Transfer(Offer)`，進入 `Offered`，`deadline = 現在 + 60 秒`。`detector.pending()` 為真時，`select!` 多一個 50 毫秒的計時分支，到期就 `flush()` 並當成 `Received` 送出。
     - **Offered**：收到的資料丟棄。命令 `Upload`／`Download`：`spawn(…, hit.rest, …)`，進入 `Transferring`。命令 `CancelTransfer` 或到達 `deadline`：對 channel 寫出 `ABORT`，送 `Finished { ending: Cancelled, files: 空 }`，回 `Terminal`。`TerminalInput` 丟棄。`Resize` 照常處理。
     - **Transferring**：另設 `pending: Option<Vec<u8>>`（等著交給引擎的一塊資料）。`select!` 五個分支：
       - `channel.wait()`，條件 `pending.is_none()`：收到資料就放進 `pending`。
       - `to_engine.reserve()`，條件 `pending.is_some()`：拿到 permit 後 `permit.send(pending.take().unwrap())`。
       - `from_engine.recv()`：`channel.data(…).await`。
       - 命令：`CancelTransfer` 把 `cancel` 設為真；`TerminalInput` 丟棄；`Resize` 照常。
       - `&mut running.task` 完成：依序送出 `Event::Counted { received: wire_in, sent: wire_out }`、`Finished { ending, files }`、把 `leftover` 切 8192 送 `Received`，然後回 `Terminal`。
     - **不可以**把交給引擎的動作寫成 `to_engine.send(data).await`：那樣在等待期間不會排空 `from_engine`，兩個方向同時塞滿時會互相卡死。
     - 進度：傳給 `spawn` 的閉包以 `try_send` 送 `Notice::Transfer(Progress)`（滿了就丟掉這一筆）並呼叫 `wake`。
  3. 連線被取消或 channel 關閉時：`cancel` 設為真，不等待引擎執行緒。
- **不可做**：不在 tokio task 內直接做檔案讀寫；不把傳輸中的位元組送給終端；不記錄檔名。
- **驗收**：P14-05 的測試（這個項目本身先確認共用關卡通過，且既有的 `ssh_integration_*` 測試全數通過）。
- **下游**：P14-03。

#### P14-03 Workspace 傳輸狀態

- **目的**：UI 能知道每個分頁的傳輸狀態並回覆邀請。
- **檔案**：新增 `src/workspace_transfer.rs`；修改 `src/workspace.rs`、`src/main.rs`。
- **作法**：
  1. `Tab` 加 `transfer`、`notice` 欄位（3.8）。`TransferState` 定義在 `src/transfer_ui.rs`；這個項目先建立該檔並只放型別與 `summary`、`human`。
  2. `Workspace::poll` 遇到 `Notice::Transfer` 轉呼叫 `workspace_transfer` 的處理函式：
     - `Offer(d)`：`tab.transfer = Some(Offered(d))`，`tab.notice = None`。
     - `Progress(p)`：狀態是 `Active` 就更新 `progress`。
     - `Finished`：`tab.transfer = None`，`tab.notice = Some(summary(…))`，並用 `layout::log` 寫一行，只含工作階段編號、方向、檔案數、位元組數、結果。
  3. 新增 `Workspace::answer_transfer(&mut self, id: Identity, request: Request)`：送對應的 `Command`，狀態改 `Active { started: 現在, progress: None }`。
  4. 新增 `Workspace::cancel_transfer(&mut self, id: Identity)`：送 `Command::CancelTransfer`。
  5. 連線結束、失敗、重連、移除分頁時清掉 `tab.transfer`。
  6. `snapshots()` 的每個工作階段多一個 `"transfer"`：無傳輸為 `null`，否則 `{"direction":"Upload"|"Download","bytes":n,"total":n|null}`。
  7. `workspace_ui::ssh` 傳給 `terminal_view::view` 的 `enabled` 加上條件 `tab.transfer.is_none()`。
- **驗收**：
  - 新測試 `transfer_summary_table`：5.5 的每一列。
  - 新測試 `transfer_human_table`：`0 → "0 B"`、`1023 → "1023 B"`、`1024 → "1.0 KB"`、`1536 → "1.5 KB"`、`1048576 → "1.0 MB"`、`1073741824 → "1.0 GB"`。
  - 其餘由 P14-05 驗證。
- **下游**：P14-04、P14-05。

#### P14-04 選檔對話框與進度列

- **目的**：使用者看得到邀請、選得了檔、看得到進度、按得到取消。
- **檔案**：`src/transfer_ui.rs`、`src/workspace_ui.rs`、`src/ui.rs`、`src/settings.rs`、`src/app.rs`。
- **作法**：
  1. `Settings` 加 `download_dir`（3.8）。
  2. `transfer_ui::ask` 與 `transfer_ui::status` 依 3.8、5.4。
  3. `workspace_ui::ssh` 的簽章改為 `ssh(app: &mut App, ui: &mut Ui)`（需要讀寫 `settings.download_dir`）。
  4. 每幀檢查選取分頁：`transfer` 是 `Offered(d)` 且這個邀請還沒問過（用 `ui.ctx().data` 以 `("transfer-asked", session, generation)` 記錄）→ 呼叫 `ask`。有結果：`Download` 的資料夾寫回 `settings.download_dir`，呼叫 `answer_transfer`。沒結果：呼叫 `cancel_transfer`。
  5. `workspace_ui::status`：有 `transfer` 時改畫 `transfer_ui::status`，回傳 `true` 就呼叫 `cancel_transfer`。流量數字改用 `human()`。
- **不可做**：`ask` 以外的地方不得開原生對話框；不得在測試中呼叫 `ask`。
- **驗收**：
  - 新測試 `settings_download_dir_defaults_and_round_trips`：舊設定檔（沒有這個欄位）讀得進來且值為空字串；寫出再讀回值不變。
  - `rg -n "rfd::FileDialog" src` 的結果只在 `src/app.rs`（既有 4 處）、`src/ssh_form.rs`、`src/transfer_ui.rs`。
  - 手動檢查項目列入 P16-03。
- **下游**：P15-02。

#### P14-05 SSH 傳輸整合測試

- **目的**：從 SSH 封包到終端畫面與磁碟檔案的整條路徑有自動化證據。
- **檔案**：`test/support/ssh.rs`、`test/ssh_integration.rs`、`src/app_tests.rs`。測試替身依 2.3 的固定方式引用。
- **作法**：測試 server 的 `Server` 加一個 `pub zmodem: Arc<ZmodemPeer>`：
  - `offered: Mutex<Vec<(String, Vec<u8>)>>`（收到 `sz\r` 時要送出的檔案）。
  - `received: Arc<Mutex<Vec<(String, Vec<u8>)>>>`（收到 `rz\r` 後收下的檔案）。
  - 內部 `input: Mutex<Option<std::sync::mpsc::Sender<Vec<u8>>>>`。
  - `data()` 的處理順序：`input` 有值就把資料轉給它；資料等於 `b"rz\r"` 就開執行緒，先寫 `b"rz waiting to receive.\r\n"`，跑 `receive_files`，結束後清掉 `input` 並寫 `b"DONE-RZ\r\n"`；資料等於 `b"sz\r"` 就開執行緒跑 `send_files(announce = true)`，結束後寫 `b"DONE-SZ\r\n"`；其餘維持原行為。
  - 執行緒寫回 SSH：在 `data()` 內取得 `session.handle()` 與 `tokio::runtime::Handle::current()`，於執行緒內 `block_on(handle.data(id, …))`。
- **驗收**：
  - `ssh_integration_zmodem_upload`：送 `rz\r`；收到 `Offer(Upload)`；送 `Command::Upload`（兩個 `tmp/` 下的檔案，其一為 300 KiB 隨機內容）；最後收到 `Finished { ending: Completed }`；`server.zmodem.received` 的內容與來源相同。
  - `ssh_integration_zmodem_download`：`offered` 放兩個檔案；送 `sz\r`；收到 `Offer(Download)`；送 `Command::Download(暫存資料夾)`；結束後資料夾內兩個檔案內容相同，沒有 `.part`。
  - `ssh_integration_zmodem_terminal_is_clean`：把整個過程的 `Received` 位元組餵進 `Terminal`，畫面含 `rz waiting to receive.` 與 `DONE-RZ`，**不含** `**` 加 `B01` 的字樣，也不含 `B00`、`B09` 標頭字樣。
  - `ssh_integration_zmodem_counts_once`：`Manager` 的 `received` 等於「所有 `Received` 位元組」加「`Counted.received`」；`sent` 同理。
  - `ssh_integration_zmodem_cancel_offer_and_transfer`：邀請階段取消 → `Finished { Cancelled }`，之後送 `echo\r` 仍能回顯。傳輸中取消 → 3 秒內 `Finished { Cancelled }`，下載資料夾沒有殘留檔案。
  - `ssh_integration_zmodem_ignores_input_during_transfer`：傳輸中送 `TerminalInput`，檔案內容仍正確。
  - `app_e2e_zmodem_upload_through_workspace`（`src/app_tests.rs`）：經 `Workspace::answer_transfer` 完成上傳；過程中 `tab.transfer` 依序是 `Offered`、`Active`、`None`；`tab.notice == Some("已上傳 1 個檔案")`；`snapshots()` 與 `layout::logs(1000)` 都不含檔名。
- **下游**：P16-01。

---

### P15 串口／TCP 整合

#### P15-01 串口 worker 接上偵測器與引擎

- **目的**：串口與 TCP 終端也能 rz／sz。
- **檔案**：新增 `src/worker_transfer.rs`；修改 `src/worker.rs`、`src/main.rs`。
- **作法**：
  1. 依 3.7 擴充型別與 `Worker` 欄位。
  2. 把 `transmit` 的寫入迴圈抽成 `write_all(port, data, stop, on_written: &mut dyn FnMut(&[u8])) -> Result<(), String>`；`transmit` 改為呼叫它並在回呼中送 `Event::Sent`。
  3. `run()` 讀到資料後：
     - `zmodem` 為假或 `port.datagram()` 為真：若 `detector.pending()` 先 `flush()` 併入，然後照原本方式送 `Received`。
     - 否則 `detector.feed`；`passthrough` 送 `Received`；有 `hit` 就呼叫 `worker_transfer::run(…)`。
     - `detector.pending()` 持續超過 50 毫秒：`flush()` 並送 `Received`。
  4. `worker_transfer::run`：
     1. `cancel_transfer` 設為假，送 `Event::TransferOffer`。
     2. 等待最多 60 秒。期間持續 `port.read` 並丟棄；處理命令：`Upload`／`Download` 進下一步；`Write` 不送出但回 `Event::WriteDone`；`TerminalReply`、`StopFile` 丟棄；`File(_, g)` 回 `Event::FileDone(g)`；`Signals` 照常執行。`cancel_transfer` 為真、逾時、`stop`：寫出 `ABORT`，送 `TransferDone { ending: Cancelled, … }`，返回。
     3. 以 `PortLink` 執行 `send_files`（`announce = false`）或 `receive_files`，`initial = hit.rest`。
     4. 送 `TransferDone`；`leftover` 以 `Received` 送出。
  5. `PortLink`：
     - `read`：迴圈 `port.read`；有資料即回；`stop` 為真回 `Err`；`port.ready()` 變假回 `Err`；超過 `timeout` 回 `Ok(0)`；每圈睡 2 毫秒（`timeout` 為 0 時只讀一次）。
     - `write`：`write_all`，回呼為空（不送 `Event::Sent`）。
     - `cancelled`：`stop || cancel_transfer`。
     - `progress`：`try_send(Event::TransferProgress)`，滿了就丟掉。
- **不可做**：傳輸位元組不得以 `Event::Received` 或 `Event::Sent` 送出。
- **驗收**：共用關卡通過；既有三個 `raw_regression_*` 測試通過。功能驗證在 P15-03。
- **下游**：P15-02。

#### P15-02 App 傳輸狀態與互斥

- **目的**：傳輸不與既有的發送、排程、檔案發送互相干擾，傳輸內容不流進接收畫面。
- **檔案**：`src/app.rs`、`src/workspace_ui.rs`、`src/ui.rs`。
- **作法**：
  1. `App::poll` 開頭：有 worker 時 `worker.zmodem.store(workspace.raw_terminal_enabled && settings.mode != "UDP")`。
  2. 事件處理：
     - `TransferOffer(d)`：`schedule` 存在、`file_sending` 或 `busy` 為真 → `cancel_transfer.store(true)` 並 `fail("正在發送，已拒絕檔案傳輸。")`；否則 `transfer = Some(Offered(d))`。
     - `TransferProgress(p)`：更新 `Active` 的 `progress`。
     - `TransferDone`：`transfer = None`；`status = summary(…)`；對 `workspace.raw` 套用 `Event::Counted`；`received += wire_in`；`transmitted += wire_out`。**不呼叫** `trace_data`、不寫 `output`、不寫 `wave`、不寫 `capture`。
  3. 新增 `App::answer_transfer(request)`（送 worker 命令並把狀態改 `Active`）與 `App::cancel_transfer()`（設旗標）。
  4. `transfer.is_some()` 時：`send`、`start_schedule`、`send_file` 以 `fail("檔案傳輸中，請先等待完成或取消。")` 拒絕；`workspace_ui::raw` 的 `enabled` 為假。
  5. `disconnect()` 清掉 `transfer`。
  6. `workspace_ui::raw` 在 `Offered` 且未問過時呼叫 `transfer_ui::ask`（同 P14-04 的規則）。底部狀態列有 `transfer` 時在最後畫 `transfer_ui::status`。
- **驗收**：P15-03。
- **下游**：P15-03。

#### P15-03 串口／TCP 傳輸端到端測試

- **目的**：證明串口路徑的傳輸正確，且傳輸內容沒有洩漏到任何顯示與紀錄。
- **檔案**：`src/app_tests.rs`（超過 900 行就拆出 `src/app_transfer_tests.rs`）。
- **作法**：TCP Client 模式，測試端的 `TcpStream` 包成 `Link`，在另一條執行緒扮演 `rz` 或 `sz`。
- **驗收**：
  - `raw_zmodem_upload_over_tcp`：對端送 `rz waiting to receive.\r\n` 與 ZRINIT 並執行 `receive_files`；App 收到邀請後 `answer_transfer(Upload)`；對端收到的檔案內容相同。
  - `raw_zmodem_download_over_tcp`：對端 `send_files(announce = true)`；資料夾內檔案內容相同。
  - `raw_zmodem_bytes_stay_out_of_views`：傳輸一個內容含獨特標記字串的檔案後，`app.output`、`app.trace`、`layout::logs(1000)` 都不含該標記；`app.wave.history.end` 只增加終端文字的位元組數；`app.received` 等於「終端文字位元組」加「`wire_in`」。
  - `raw_zmodem_disabled_without_terminal_mode`：`raw_terminal_enabled = false` 時送 ZRINIT，不產生邀請，位元組原樣出現在 `app.output`。
  - `raw_zmodem_rejected_while_sending`：`file_sending = true` 時送 ZRINIT → 沒有邀請，對端收到 `ABORT`。
  - `raw_zmodem_blocks_send_during_transfer`：`Active` 期間 `app.send("x", false)` 回 `false`。
  - `raw_zmodem_cancel`：傳輸中 `cancel_transfer()` → 3 秒內 `transfer` 變 `None`，對端收到 `ABORT`。
- **下游**：P16-01。

---

### P16 收尾

#### P16-01 文件更新

- **目的**：使用者文件與追蹤文件反映實際狀態。
- **檔案**：`README.md`、`TODO-putty-rust-integration.md`、本檔。
- **作法**：
  - `README.md`：新增「檔案傳輸（rz/sz）」一節：用法、下載位置行為、同名改名、取消方式、不支援項目（UDP、續傳、覆寫）、未實機驗收的項目。更新版面說明。
  - `TODO-putty-rust-integration.md`：在「議題與討論」加一列指向本檔；新增 `DEC-007：rz/sz 走終端內 ZMODEM，SFTP/SCP 仍為 FUT-05`。**不改既有紀錄**。
- **驗收**：`rg -n "rz|sz|ZMODEM" README.md` 有結果；README 沒有宣稱 P13-09、P16-03 尚未通過的項目已通過。
- **下游**：P16-02。

#### P16-02 全量驗證、建置、封裝

- **目的**：交付物可從乾淨狀態重建。
- **檔案**：只產生證據。
- **驗收**：
  - 第 7 節四個共用關卡結束碼皆為 0。
  - `bash build.sh` 結束碼 0（含 1000 行檢查）。
  - `python test/ui-smoke.py bin/serial-assistant-rust.exe` 分頁 0、4、5 都通過。
  - `bash pack-release.sh` 結束碼 0；`python test/package-smoke.py` 與 `python test/deploy-smoke.py` 依其原本的用法通過。
  - `cargo test` 的測試總數 ≥ P10-01 的基線數量 + 60。
  - 所有輸出存到 `tmp/verify/P16-02/<序號>/`。
- **下游**：P16-03。

#### P16-03 對真實 OpenSSH、PTY 與 GNU lrzsz 的自動化驗收

- **目的**：把原本要人手操作的檢查表，凡是能自動化的都對真實環境跑過並留下證據。
- **環境（2026-12-29）**：使用者機器上的 WSL 發行版 `dul-ci`（Ubuntu 22.04.5、OpenSSH 8.9p1、核心 6.6.87.2）。GNU lrzsz 0.12.21 以 `apt-get download` 取得官方套件後解到工作暫存區使用，**沒有安裝到發行版**。sshd 為臨時啟動、只聽 127.0.0.1:42222、用臨時金鑰與獨立設定檔，測試後已停止並刪除金鑰。
- **檔案**：新增 `test/openssh_lrzsz.rs`（`[[test]] openssh_lrzsz`，兩個 `#[ignore]` 測試）；修改 `test/openssh-interop.sh`（CI 有 lrzsz 時一併執行，沒有就以結束碼 3 明確回報未執行）。
- **結果**：見下方檢查表的「自動化結果」欄。兩個測試連續執行 3 次皆通過。
- **剩餘**：畫面觀感、原生對話框、實體串口、使用者自己的主機，移到 P16-04。

#### P16-04 需要人與硬體的驗收

- **執行者**：使用者。未執行的項目維持 TODO，**不得標 DONE**。
- **已改由自動化完成的部分（2026-12-29）**：
  - 介面互動（原 ISSUE-16）：`src/ui_tests.rs` 以合成的滑鼠事件驅動真正的介面程式碼。`ui_tabs_switch_and_the_ssh_tab_has_no_serial_row`、`ui_advanced_and_checksum_rows_toggle`、`ui_port_and_baud_menus`、`ui_ssh_form_and_session_strip`、`ui_hover_texts` 全部通過。
  - 取消按鈕：`raw_zmodem_cancel_button_in_the_status_bar`、`app_e2e_zmodem_cancel_button_on_the_ssh_tab` 以滑鼠按下狀態列的「取消」，傳輸確實停止。
  - 100 MB 以上：中途取消改為 120 MB；另加 `openssh_lrzsz_large_file_round_trip`，120 MB 經真實 `sz` 下載、換名後經真實 `rz` 上傳，由遠端 `cmp` 確認兩份相同（除錯版下載約 26 MiB/s、上傳約 37 MiB/s）。
- **仍需要使用者的項目**：
  1. **原生的選檔視窗與資料夾視窗**：它們不在 egui 內，無法自動化。在程式視窗裡實際做一次 `rz` 與 `sz`，確認視窗會跳出、取消視窗會放棄傳輸。
  2. **畫面觀感**：打字、`cat` 大檔、`top`、`vim` 的流暢度與繪製是否正確。（功能與數字已驗。）
  3. **使用者自己的主機**：不同版本的 lrzsz、不同的 shell、有延遲的網路。
  4. **實體串口**：接一台有 lrzsz 的裝置，勾選「互動終端」後做 `rz`、`sz`。這台機器有 COM1 與 COM10，但執行者不知道另一端接的是什麼，沒有往裡面送過任何資料。**串口路徑目前只有經 TCP 的自動化測試，沒有任何實體串口的證據。**
  5. **Linux 與 macOS 的建置**（含 `rzsz` 與真實 lrzsz 測試）：CI 腳本已備妥，但需要推上 GitHub 才會執行；執行者沒有 commit 或 push。

#### P19 使用者實測回報的修正（2026-12-29）

使用者依 D-12 實測後回報四件事，要求「仿照 putty.exe 一樣的操作」。以下是定案的行為，之後修改終端輸入時以此為準。

- **P19-01 密碼欄 Enter**
  - 原因：單行輸入欄在按下 Enter 的那一幀會先失去焦點，原本的判斷「仍有焦點且按下 Enter」永遠不成立。
  - 修正：`src/workspace_ui.rs` 改判斷「因 Enter 而失去焦點」。
  - 驗收：`ssh_prompt_enter_submits_the_password`（打字、按 Enter、連線進入 Ready）。把判斷式換回舊寫法時此測試會失敗，已實際確認。
- **P19-02 鍵盤**（`src/terminal_view.rs`）
  - Tab、Esc、方向鍵：終端有焦點時鎖定焦點（`set_focus_lock_filter`），egui 不再拿它們移動或放掉焦點。
  - Ctrl+C、Ctrl+X、Ctrl+V：視窗系統會把它們轉成剪貼簿事件，原本 Ctrl+C 在沒有選取時**什麼都不送**。現在一律送出 0x03、0x18、0x16。
  - Ctrl 加標點：`[`→0x1b、`\`→0x1c、`]`→0x1d、`-` 與 `/`→0x1f、`` ` ``→0x1c、`?`→0x7f（原本因按鍵名稱比對錯誤而全部無效）。
  - 終端有焦點時停用介面縮放快速鍵（Ctrl+-、Ctrl+0、Ctrl++）。
  - Shift+PageUp／PageDown 回看歷史；有任何輸入時回到最新畫面。
  - SSH 終端在沒有其他元件要鍵盤時自動取得焦點（登入後不必先點一下）；「新增 SSH 連線」視窗開著時不搶。
  - 驗收：`terminal_input_tab_escape_and_arrows_stay_in_the_terminal`、`terminal_input_control_keys_are_sent_as_control_characters`、`terminal_input_shift_page_keys_scroll_and_typing_returns`，以及 `ssh_prompt_enter_submits_the_password` 的後半（登入後不點擊，`ls`、Tab、Esc、Ctrl+C 共 5 個位元組送達測試伺服器，焦點仍在終端）。
- **P19-03 滑鼠**（`src/terminal_select.rs`、`src/terminal_view.rs`）
  - 拖曳選取，放開即複製；選取起點是按下滑鼠的位置（原本是偵測到拖曳的位置，會漏掉第一個字）。
  - 雙擊選取同一類字元的連續區段並複製；分類照 PuTTY 預設：空白、標點、文字三類，其中 `"`、`-`、`.`、`/`、`_` 算文字，所以路徑與主機名稱會整段選到。三擊選整行。
  - 右鍵、Shift+Insert、Ctrl+Shift+V 貼上；Ctrl+Shift+C 複製選取範圍，沒有選取時複製整頁。
  - 驗收：`terminal_select_word_follows_putty_classes`、`terminal_select_line_and_reversed_span`、`terminal_input_selecting_copies_like_putty`、`terminal_input_paste_with_the_mouse_or_shift_insert`。
- **與 PuTTY 的已知差異**
  1. Ctrl+Insert 也送出 0x03：視窗系統把它和 Ctrl+C 合成同一個事件，分不出來。複製請用選取。
  2. 剪貼簿是空的時候按 Ctrl+V 不會送出 0x16（視窗系統不產生事件）。
  3. 雙擊後拖曳不會以字為單位延伸；沒有中鍵與 Shift+點擊延伸選取；選字不跨越自動換行。
  4. 遠端程式要求滑鼠回報時（例如 `vim` 的 `mouse=a`）不會把滑鼠事件送過去，滑鼠一律用於選取。
  5. 自動取得焦點只做在 SSH 分頁；串口的「終端」分頁仍要先點一下終端區域（避免誤把按鍵送進串口）。
- **未經實機確認**：以上都由合成的鍵盤與滑鼠事件驗證；真實視窗裡的實際手感等使用者回報。

#### P20 根目錄可點選的啟動器與圖示（2026-12-29，使用者要求）

- **開工前的現況**：根目錄啟動器（Windows `tty-rs.exe`、macOS `tty-rs.app`、Linux `tty-rs`）與 `assets/icon.png` 在提交 54f3dd1 就已存在，`build.sh` 與 `pack-release.sh` 也已產生並封裝它們。這次補的是兩個實際缺口。
- **P20-01 圖示**（`build.rs`、新檔 `build_icon.rs`）
  - 原本 Windows 執行檔只內嵌 256 像素一種尺寸；原圖縮到 16 像素時波形糊成一團。
  - 現在內嵌 16、20、24、32、48、64、128、256 八種；24 以下由 `build_icon.rs` 對齊像素格重畫，32 以上沿用原圖。
  - 驗收：`python tmp/verify/icon/pe_icons.py tty-rs.exe bin/*.exe` 列出三個執行檔的圖示群組皆為八種尺寸；對照圖 `tmp/verify/icon/1/small-compare.png`（上排原圖縮小、下排內嵌版本）已目視確認。
  - 未改：egui 與 WebView 視窗圖示仍交給作業系統從原圖縮放；macOS 的 ICNS 仍由 `sips` 從原圖產生。
- **P20-02 Linux 桌面項目**（新檔 `src/desktop_entry.rs`、`src/launcher.rs`）
  - 啟動器每次啟動時讓根目錄的 `tty-rs.desktop` 指向目前的安裝位置；`--install-desktop-entry`／`--remove-desktop-entry` 在使用者的應用程式選單註冊或移除。其他平台對這兩個參數回結束碼 2 並說明原因。
  - 安裝路徑含 `%` 或控制字元時明確拒絕。`%` 的限制是實測發現的：規格允許寫成 `%%`，但 GLib 在讀到它之前就先找執行檔，項目永遠無法啟動。
  - 驗收：`desktop_entry` 的 4 個單元測試；在 WSL `dul-ci` 用官方 `desktop-file-validate` 驗證（結束碼 0），並用 `gio launch` 實際啟動一個路徑含空白、`$`、引號、反引號的項目，目標程式確實被執行（`tmp/verify/desktop/1/launch.txt`）；`test/package-smoke.py` 加了 Linux 專用的檢查，**只會在 Linux CI 執行，本機沒有跑過**。
  - `src/desktop_entry.rs` 裡設定檔案可執行權限的 `cfg(unix)` 區段在 Windows 上不會被編譯，尚未經過編譯器檢查。
- **P20-03（TODO）**：真實 Linux 桌面上雙擊 `tty-rs.desktop`、選單項目與圖示的顯示；macOS 上 `tty-rs.app` 的雙擊與圖示。本機只有 Windows，這兩項沒有證據。

#### 原始實機檢查表與自動化結果

「自動化結果」是 `test/openssh_lrzsz.rs` 經由真實 SSH worker 對上述環境執行的結果；標「需人工」的部分列在 P16-04。

| # | 步驟 | 預期 | 自動化結果（2026-12-29） |
|---|---|---|---|
| 1 | SSH 連上 Linux 測試主機，快速打字 | 回顯沒有可察覺的延遲 | 通過：40 次按鍵回顯往返，中位數 0.2–0.6 毫秒、最慢 1.1 毫秒（loopback）。觀感需人工 |
| 2 | `cat` 一個 5 MB 的文字檔 | 捲動流暢，結束後可立即輸入 | 通過：5.1 MB 於 2.0–2.5 秒收完並完成終端解析（除錯版約 2 MiB/s），之後 1 秒內可執行指令。捲動觀感需人工 |
| 3 | `top`、`vim` 開檔編輯存檔離開 | 畫面正確，視窗調整大小後正確 | 通過：`vi` 插入兩行、用方向鍵回上一行續寫、`:wq`，`cat` 內容正確；`top` 畫出畫面並以 `q` 離開；尺寸 30×100 傳到 PTY。繪製正確性需人工 |
| 4 | 遠端執行 `rz`，選 2 個檔案 | 不出現 `**B01…` 亂碼；兩邊內容相同 | 通過：上傳 700 位元組與 1 MiB 兩個檔案，再以 `sz` 下載回來逐位元組相同；終端沒有出現協定標頭。選檔視窗需人工 |
| 5 | 遠端執行 `sz 檔案`，選資料夾 | 檔案相同；再傳一次得到 `檔名 (1)` | 通過：內容相同、沒有 `.part`；第二次下載存成 `small (1).bin`。資料夾視窗需人工 |
| 6 | 遠端執行 `rz` 後取消 | 終端回到提示字元，可繼續輸入 | 通過：拒絕邀請後 shell 可立即執行指令 |
| 7 | 傳輸大檔，中途取消 | 幾秒內停止；沒有殘留 `.part` | 通過（40 MB）：5 秒內結束、資料夾為空、取消後終端只收到提示字元（不到 4 KiB、不含協定位元組）。100 MB 與取消按鈕需人工 |
| 8 | 遠端已有同名檔時再 `rz` 上傳 | 顯示「略過」 | 通過：真實 `rz` 回 ZSKIP，結果為 `Skipped` |
| 9 | 實體串口接有 lrzsz 的裝置 | 同上 | **未驗**：需要硬體（P16-04） |
| 10 | 檢查 log | 沒有檔名、路徑、檔案內容 | 通過：測試後 log 不含任何傳輸過的檔名 |

---

### P17 內建 Rust 版 rz／sz（2026-12-29 使用者追加）

使用者原話：「將lrzsz也改成rust版本進來，變成本程式內建功能」。

**重要界線**：這一組做的是「遠端那一側的程式」，兩端用的是同一套引擎。它讓沒有安裝 lrzsz 的主機也能傳檔，也讓測試能用真實程序與管線對接，但**不能證明與 GNU lrzsz 相容**；P13-09 與 P16-03 第 4、5 條的意義不變。

#### P17-01 內建 rz／sz 程式

- **目的**：提供等同 lrzsz `rz`、`sz` 的指令，經由標準輸入與輸出跑 ZMODEM。
- **檔案**：新增 `src/lrzsz.rs`（lib）、`src/rzsz.rs`（bin `rzsz`）；修改 `src/lib.rs`、`src/main.rs`、`Cargo.toml`（`[[bin]] rzsz`）。
- **介面**：
  - `rzsz rz [--directory 資料夾]`：接收到資料夾（預設目前資料夾）。
  - `rzsz sz 檔案 [檔案…]`：傳送。
  - 執行檔改名或連結成 `rz`、`sz` 時不需要子命令。
  - 主程式 `serial-assistant-rust --rz […]`、`--sz 檔案…` 行為相同。
  - 為相容 lrzsz，接受並忽略 `-b -e -q -v -E -p -Z -8` 與對應長選項；`-y`（覆寫）明確拒絕，因為同名一律改名保存。
  - `rz` 帶檔名參數時報錯（對應 lrzsz 的 `garbage on commandline`）。
  - 結束碼：成功 0；傳輸失敗、取消或有檔案失敗 1；參數錯誤、檔案或資料夾不存在 2。被對方略過的檔案會列出但不算失敗。
  - 標準輸入是終端時，Unix 以 `stty` 切換成原始模式並在結束時還原；Windows 主控台不支援，只能經由管線。
- **不可做**：不新增相依套件；`rzsz` 不得連結 GUI 相關程式庫（只用 lib 的模組）。
- **驗收**：`lrzsz_parse_table`、`lrzsz_report_exit_codes`、`lrzsz_program_selection` 通過。

#### P17-02 程序層級驗證

- **目的**：證明真的能當獨立程式用，而不只是函式呼叫。
- **檔案**：新增 `test/rzsz_process.rs`（`[[test]] rzsz_process`）、`test/support/child.rs`（由 `test/zmodem_lrzsz.rs` 抽出共用）。
- **驗收**：
  - `rzsz_sz_process_sends_to_the_engine`、`rzsz_rz_process_receives_from_the_engine`：子程序與引擎對接，內容相同，結束碼 0。
  - `rzsz_sz_process_to_rz_process`：兩個獨立程序以作業系統管線互接，空檔、小檔、2 MiB 檔內容相同，兩者結束碼 0。
  - `rzsz_rz_never_overwrites`：資料夾已有同名檔時存成 `small (1).txt`，原檔不變。
  - `rzsz_desktop_program_flags`：主程式的 `--sz`、`--rz`。
  - `rzsz_usage_errors_and_renamed_program`：各種參數錯誤的結束碼為 2；複製成 `sz` 後不需子命令。

#### P17-03 建置與封裝

- **檔案**：`build.sh`、`build.ps1`、`pack-release.sh`、`test/package-smoke.py`。
- **驗收**：`bash build.sh` 後 `bin/rzsz(.exe)` 存在；封裝內有 `bin/rzsz(.exe)`；`package-smoke.py` 多一行 `PASS: packaged rzsz transfers a file between its sz and rz programs`。

---

### P18 程式慣例與 MCP 查詢（2026-12-29 使用者追加）

使用者重申的慣例：執行檔放 `./bin`、設定放 `./etc`、資料放 `./data/[DB_NAME]`、部署測試放 `./test`、暫存放 `./tmp`（可自由操作含刪除）、紀錄放 `./logs` 且命名為 `[PROG_NAME]_YYYYMMDD.log`、以 `build.sh` 編譯、`pack-release.sh` 打包、`setenv.app` 啟用環境。並要求程式有 MCP 服務，能即時查詢各種狀態與 log。

現況盤點（2026-12-29）：

| 慣例 | 現況 |
|---|---|
| 執行檔在 `./bin` | `bin/serial-assistant-rust`、`bin/rzsz`；根目錄的 `tty-rs` 啟動器是 AGENTS.md 明列的例外 |
| 設定在 `./etc` | `etc/settings.json`（含新增的下載資料夾）、`etc/sessions.json`、`etc/app.json` |
| 資料在 `./data` | 只有 WebView 引擎資料；下載檔案存到使用者每次選的資料夾（D-02） |
| 測試在 `./test` | 整合與部署測試都在 `test/`；需要存取私有函式的單元測試依既有作法留在 `src/` |
| 暫存在 `./tmp` | 測試暫存、驗證證據、封裝產物都在 `tmp/` |
| 紀錄檔 | `logs/tty-rs_YYYYMMDD.log`；**`rzsz` 還沒有紀錄檔（P18-01）** |
| 建置與封裝 | `build.sh`、`pack-release.sh`、`setenv.app` 皆已涵蓋 `rzsz` |
| MCP | 既有 6 個唯讀工具；**串口／TCP 的傳輸狀態與 `rzsz` 的 log 還查不到（P18-02）** |

#### P18-01 rzsz 每日紀錄檔

- **目的**：`rzsz` 是新的程式，依慣例要有自己的紀錄檔。
- **檔案**：`src/layout.rs`、`src/lrzsz.rs`。
- **作法**：
  1. `layout` 新增 `log_to(program, message)` 與 `logs_of(program, lines)`；既有 `log`、`logs` 改為以 `tty-rs` 呼叫它們。
  2. `rzsz` 每次執行寫兩行到 `logs/rzsz_YYYYMMDD.log`：開始（程式、方向、檔案數）與結束（結果、檔案數、位元組數、結束碼）。**不寫檔名與路徑。**
  3. 只有在安裝根目錄已經有 `logs` 資料夾時才寫；不存在就不建立（`rzsz` 可能被單獨複製到 `/usr/local/bin` 之類的地方，不該在那裡建資料夾）。
- **驗收**：
  - `layout_log_names_follow_program`：`log_to("rzsz", …)` 寫入 `rzsz_YYYYMMDD.log`，`logs_of("rzsz", n)` 讀得回來；`logs_of` 拒絕含路徑分隔或 `..` 的程式名稱。
  - `rzsz_process` 的測試加一項：傳輸後 `logs/rzsz_YYYYMMDD.log` 有結束那一行，且不含檔名。

#### P18-02 MCP 即時查詢傳輸狀態與各程式的 log

- **目的**：新功能的狀態也要能經由 MCP 即時查到。
- **檔案**：`src/protocol.rs`、`src/app.rs`、`src/workspace.rs`、`src/transfer_ui.rs`、`src/workspace_transfer.rs`、`assets/dashboard.html`。
- **作法**：
  1. 記錄每條連線最近一次傳輸的結果（方向、結果代碼、完成／略過／失敗的檔案數、位元組數、結束時間），不含檔名與錯誤文字。
  2. 快照的每個工作階段多一個 `last_transfer`；串口／TCP 連線的 `transfer` 與 `last_transfer` 也要填（原本只有 SSH 分頁有）。
  3. 新增唯讀工具 `list_transfers`：列出每個工作階段進行中與最近一次的傳輸。
  4. `get_logs` 新增選用參數 `program`（`tty-rs` 或 `rzsz`，預設 `tty-rs`）。
  5. WebView 儀表板的工作階段列加上傳輸狀態。
- **不可做**：MCP 維持唯讀；不得輸出檔名、路徑、終端內容。
- **驗收**：
  - `mcp_lifecycle_and_read_only_tools`：工具數 7，全部 `readOnlyHint`。
  - `mcp_list_transfers_and_program_logs`：`list_transfers` 回傳各工作階段的 `transfer`、`last_transfer`；`get_logs` 的 `program` 為 `rzsz` 可用、其他值回 `-32602`。
  - `raw_zmodem_upload_over_tcp` 加斷言：傳輸後快照中串口工作階段的 `last_transfer.result == "Completed"`。
  - `app_e2e_zmodem_upload_through_workspace` 加斷言：`last_transfer` 存在且快照不含檔名。

#### P18-03 部署驗證與文件

- **檔案**：`test/deploy-smoke.py`、`README.md`、本檔。
- **驗收**：
  - `deploy-smoke.py` 的必要工具清單加入 `list_transfers`，並呼叫 `get_logs` 帶 `program: "rzsz"`。
  - `package-smoke.py` 通過。
  - 對執行中的程式以 MCP 實際查詢一次（`list_transfers`、`get_logs`），把回應存到證據資料夾。
  - README 的 MCP 表格與「啟動與目錄」更新。

---

## 7. 共用關卡（每個項目送審前都要跑）

```bash
cargo fmt --check
cargo clippy --locked --features webview --all-targets -- -D warnings
cargo test --locked --features webview
wc -l src/*.rs test/*.rs test/support/*.rs | sort -n | tail -5    # 最大的檔案必須 ≤ 1000
```

需要截圖的項目另外執行：

```bash
bash build.sh
python test/ui-smoke.py bin/serial-assistant-rust.exe <分頁編號>
```

---

## 8. 上下游串接驗證矩陣

每一格是「上游產物由哪個測試在下游被驗證」。任何一格的測試不存在或失敗，下游項目不得標 DONE。

| 上游 | 下游 | 串接點 | 驗證測試 | 所屬項目 |
|---|---|---|---|---|
| 真實 lrzsz 位元組 | 編碼器 | 4.10 黃金向量 | `zmodem_golden_vectors` | P13-01 |
| 編碼器 | 解析器 | 位元組流 | `zmodem_parser_round_trips_all_encodings`、`…split_at_every_point` | P13-02 |
| 解析器 | 偵測器 | Hex 標頭判定 | `detect_real_lrzsz_headers`、`detect_split_at_every_point` | P13-03 |
| 解析器、編碼器 | 上傳引擎 | 4.7 流程 | `send_single_file_wire_format` 等 5 個 | P13-06 |
| 解析器、編碼器 | 下載引擎 | 4.8 流程 | `receive_single_file_wire_format` 等 7 個 | P13-07 |
| 上傳引擎 | 下載引擎 | `Link` | `loopback_*` 7 個 | P13-08 |
| 檔案層 | 引擎 | `Source`／`Sink` | `loopback_disk_files`、`files_*` | P13-05、P13-08 |
| 引擎 | 真實 lrzsz | stdin／stdout | `lrzsz_*` 2 個 | P13-09 |
| 工作階段契約 | SSH worker | `Command`／`Event` | `session_contract_transfer_commands`、`…counted_adds_once` | P14-01 |
| 偵測器、引擎 | SSH worker | `ssh_transfer::spawn` | `ssh_integration_zmodem_*` 6 個 | P14-05 |
| SSH worker | Workspace | `Notice::Transfer` | `app_e2e_zmodem_upload_through_workspace` | P14-05 |
| SSH worker | 終端畫面 | `Received` 不含協定位元組 | `ssh_integration_zmodem_terminal_is_clean` | P14-05 |
| SSH worker | 流量計數 | `Event::Counted` | `ssh_integration_zmodem_counts_once` | P14-05 |
| 偵測器、引擎 | 串口 worker | `worker_transfer::run` | `raw_zmodem_upload_over_tcp`、`…download_over_tcp` | P15-03 |
| 串口 worker | 接收畫面／波形／log | 傳輸位元組隔離 | `raw_zmodem_bytes_stay_out_of_views` | P15-03 |
| 串口 worker | 既有發送功能 | 互斥 | `raw_zmodem_rejected_while_sending`、`…blocks_send_during_transfer` | P15-03 |
| SSH worker | UI 喚醒 | `Wake` | `ssh_integration_wake_called_for_every_notice` | P11-02 |
| 輪巡 | 背壓 | 有界通道不變 | `app_e2e_poll_budget_drains_flood`、既有滿載取消測試 | P11-03 |
| 終端模型 | 繪製 | 格線位置 | `terminal_view_keeps_grid_for_wide_cells` | P11-04 |
| 版面 | 量測 | `terminal_top` | `ui-smoke.py` 分頁 4、5 的門檻 | P12-07 |
| 全部 | 秘密隔離 | log、快照 | `app_e2e_zmodem_upload_through_workspace`、既有 `app_e2e_two_ssh_sessions…` | P14-05 |

---

## 9. 決策與議題

### 已定決策

| ID | 決策 | 日期 |
|---|---|---|
| D-01 | 介面精簡範圍是整個程式，不只 SSH 分頁 | 2026-12-29 |
| D-02 | `sz` 下載每次跳出資料夾選擇，預設停在上次位置；同名自動改名，不覆寫 | 2026-12-29 |
| D-03 | rz/sz 同時支援 SSH 終端與串口／TCP 終端；UDP 不支援 | 2026-12-29 |
| D-04 | ZMODEM 自行實作，不新增相依套件（相依全部釘版且要過授權清冊） | 2026-12-29 |
| D-05 | 引擎採同步阻塞寫法加 `Link` trait；SSH 以獨立阻塞執行緒橋接，串口直接在 worker 執行緒執行 | 2026-12-29 |
| D-06 | 串口只在「互動終端」勾選時偵測 rz/sz，避免影響一般原始資料收發 | 2026-12-29 |
| D-07 | 傳輸位元組只計入流量，不進接收畫面、波形、收發紀錄、log、MCP | 2026-12-29 |
| D-08 | 遠端的 ZCOMMAND 一律拒絕 | 2026-12-29 |
| D-09 | 使用者要求把 lrzsz 做成 Rust 版內建：提供 `rzsz` 執行檔與主程式的 `--rz`／`--sz`（P17）。這不取代對 GNU lrzsz 的互通驗證 | 2026-12-29 |
| D-10 | 使用者重申目錄與紀錄檔慣例，並要求 MCP 能即時查詢各種狀態與 log；新增 P18 | 2026-12-29 |
| D-14 | 使用者要求「build, pack release dist, 並且 gh push release」，並選擇：全部變更提交到 main 並推送；以預發布 v0.1.0 發布。這取代 D-12 裡「提交與 CI 先不要，我自己處理」的部分 | 2026-12-29 |
| D-13 | 使用者實測回報：密碼按 Enter 要能登入；Ctrl、Tab、Esc 要忠實送進終端；要支援滑鼠雙擊複製；整體「仿照 putty.exe 一樣的操作」 | 2026-12-29 |
| D-12 | P16-04 的分工由使用者決定：實體串口「我自己測」；提交與 CI「先不要，我自己處理」（執行者不 commit、不 push）；原生視窗、畫面觀感、使用者主機「我現在去試，等我回報」 | 2026-12-29 |
| D-11 | 為了在本機取得對真實 lrzsz 的證據，使用 WSL 發行版 `dul-ci`：lrzsz 只下載解開到暫存區、sshd 為臨時的 loopback 隔離服務，測後清除。不修改使用者的 WSL、pacman、SSH 設定 | 2026-12-29 |

### 待處理議題

| ID | 狀態 | 議題 | 預設處理 | 影響項目 |
|---|---|---|---|---|
| ISSUE-01 | OPEN | 主分頁名稱縮短（資料波形→波形、SSH 終端→SSH、串口／TCP 終端→終端）尚未得到使用者明確同意 | 使用者說開工且未另行指示，即視為同意 | P12-01 |
| ISSUE-02 | OPEN | 埠與鮑率改成「文字欄加選單鈕」，拿掉「重新整理」按鈕，尚未得到明確同意 | 同上 | P12-02 |
| ISSUE-03 | OPEN | 標題列整列移除，尚未得到明確同意 | 同上 | P12-01 |
| ISSUE-04 | OPEN | 示意頁在 `tmp/ui-mockup.html`，會被清掉也不在版控 | P10-01 複製到 `docs/ui-mockup.html` | P10-01 |
| ISSUE-05 | OPEN | 工作區目前有 16 個檔案的未提交變更與 3 個未追蹤項目 | 不提交、不重設；P10-01 只記錄。是否先提交基線由使用者決定 | P10-01 |
| ISSUE-06 | RESOLVED（2026-12-29：改用 WSL 發行版 `dul-ci`，把官方 lrzsz 套件下載到工作暫存區解開使用，不安裝、不改設定；P13-09 與 P16-03 已在本機執行） | 本機沒有 lrzsz；WSL 發行版掛載失敗（`ERROR_PATH_NOT_FOUND`）；git-sdk 的 pacman 資料庫簽章不被信任，無法查詢或下載套件；沒有 docker／podman | P13-09 靠 Linux CI 或使用者的測試主機；本機維持 BLOCKED。未修改使用者的 WSL 與 pacman 金鑰設定 | P13-09 |
| ISSUE-07 | OPEN | 遠端已有同名檔時 lrzsz 的 `rz` 會略過（ZSKIP），使用者可能以為上傳成功 | 狀態列明確顯示「略過 N 個」；README 說明 | P14-03、P16-01 |
| ISSUE-08 | DEFERRED | 拖放檔案到終端自動上傳 | 不做 | — |
| ISSUE-09 | DEFERRED | 下載中斷後續傳 | 不做 | — |
| ISSUE-10 | OPEN | 實體串口的 rz/sz 需要有 lrzsz 的硬體才能驗收 | 列入 P16-03 第 9 條；未驗前不宣稱支援 | P16-03 |
| ISSUE-12 | RESOLVED | `test/ui-smoke.py` 以 `process.pid` 找結果檔；這台機器只有 MSYS Python，回報的不是 Windows 程序編號，P10-01 基線因此結束碼 1（畫面檢查本身 `passed: true`） | P10-02 改為取本次執行產生的最新結果檔 | P10-01、P10-02 |
| ISSUE-13 | RESOLVED | P11-04 的合併段寬度測試失敗：以單一 `M` 量到的格寬 9.625 是四捨五入值，實際字距約 9.633，80 欄累積 0.6 像素 | 不採用「合併段上限 16 格」的退路（圖形數會回升到 100 以上）；改成用 80 個字的總寬除以 80 當格寬，偏差不再累積。測試改為驗證 160 格的合併段 | P11-04 |
| ISSUE-14 | OPEN | 使用者的程式正在執行，`build.sh` 最後的複製步驟會被鎖住 | P10 至 P15 期間改用 `cargo build --release --target-dir target/build`，並以該執行檔跑 `ui-smoke.py`；P16-02 再執行完整的 `build.sh` | P10-01、P16-02 |
| ISSUE-15 | RESOLVED | egui 0.37 的 `egui::Id::new` 已棄用，Clippy 會擋 | 契約內的寫法改為 `egui::Id::unique("terminal-top")` | P10-02 |
| ISSUE-16 | RESOLVED（2026-12-29：`src/ui_tests.rs` 以合成滑鼠事件驗證，過程中找到並修正 V-24） | P12 的滑鼠提示、選單展開、進階列展開、表單視窗無法由靜態截圖驗證 | 以合成輸入驅動介面程式碼的測試取代人工確認；外觀仍屬 P16-04 第 2 項 | P12-07、P16-04 |
| ISSUE-11 | OPEN | 符號字元（箭頭、齒輪等）在使用者字型中是否存在未驗證 | 5.1 已限制只用確定存在的字元 | P12 全部 |

### 實作與規格的差異（已接受，2026-12-29）

公開契約 3.1–3.8 的簽章沒有變動。下列是行為或作法上的差異，原因都記在這裡，之後改動請先讀。

| # | 位置 | 差異 | 原因 |
|---|---|---|---|
| V-01 | 4.8 接收端 | ZRPOS 節流：已有一個 ZRPOS 在途、對應的 ZDATA 還沒到之前，`BadCrc`、位移不符的 ZDATA／ZEOF 不重複回 ZRPOS；重複的 ZFILE 與逾時仍會回 | 照字面每次都回，傳送端會為同一個錯誤重送很多次 |
| V-02 | `Wire` | 多了 crate 內部方法 `settle`、`skip_abort`；`skip_oo` 會先吃掉 ZFIN 標頭後面的 `0D`、`0A/8A`、`11` | 否則這些位元組會進 leftover 被畫到終端，`0x8A` 在 UTF-8 終端是亂碼。傳送端結尾因此最多多等 200 毫秒 |
| V-03 | 3.2 偵測器 | 最多保留 20 位元組（規格寫 17） | 半截標頭前面緊接的 `rz\r` 要一併保留，標頭完成後才能一起去掉 |
| V-04 | `Source::read` | 必須填滿緩衝，除非到檔尾（已寫進 trait 註解） | 4.7 以 `n < 1024` 判斷最後一塊，中途短讀會被誤判成檔尾 |
| V-05 | 4.7 傳送端 | 逾時次數以同一步驟內累計；讀檔失敗送 `ABORT` 並以 `Failed` 結束；等 ZFIN 時斷線仍算 `Completed`；`open` 失敗的檔案名稱為空字串 | 規格未寫明 |
| V-06 | 4.8 接收端 | 傳到一半收到 ZFIN：回 ZFIN、`discard`、`Failed("遠端提前結束")`，不送 `ABORT`；`sink.finish()` 失敗只記該檔 `Failed`，流程繼續 | 規格未寫明 |
| V-07 | `sanitize` | 以 `char::is_control` 過濾，連 C1 控制字元（0x80–0x9F）一起去掉 | 比規格更嚴 |
| V-08 | `DiskSink::finish` | 改名前再檢查一次目的檔是否存在，存在就報錯並刪 `.part` | Windows 的 rename 會覆寫 |
| V-09 | 測試替身 | `QueueLink::new(input, output)`、`take`、`drain`；`MemorySource::new`、`MemorySink::new`；`pipe()` 用容量 256 的有界通道 | 讓測試有背壓 |
| V-10 | P14-02 | 引擎結束後，橋接執行緒先關閉輸入佇列，再把尚未讀取的位元組併入 leftover；非同步端手上未送出的那一塊也併入 | 否則傳輸結束後緊接著到達的提示字元會遺失 |
| V-11 | P14-02 | 寫回 SSH 前把佇列中已就緒的小塊合併（上限 32 KiB） | 引擎每 1 KiB 寫一次，不合併會產生大量小封包 |
| V-12 | P14-02 | 邀請階段收到方向不符的回覆，視同取消 | 規格未寫明 |
| V-13 | P14-05 | SSH 傳輸整合測試放在新檔 `test/ssh_zmodem.rs`（`[[test]] ssh_zmodem`），不是 `test/ssh_integration.rs` | 控制單檔行數 |
| V-14 | P15-03 | 串口／TCP 傳輸測試放在新檔 `src/app_transfer_tests.rs` | 同上 |
| V-15 | P15-02 | 串口的選檔視窗由 `workspace_ui::raw_offer` 在每一幀檢查，不限於「終端」分頁 | 邀請到達時使用者可能在別的分頁，否則只能等 60 秒逾時 |
| V-16 | P14-03 | `TransferState` 多了 `direction()`、`update()`、`snapshot()` 三個方法；速度以「目前檔案」的起始時間計算 | SSH 與串口共用；多檔時速度才正確 |
| V-17 | P10-02 | `fixture_tab()` 帶一個合成的傳輸狀態 | 讓截圖能驗證進度列的外觀 |
| V-18 | 5.2 | 分頁正在傳輸時，標籤後面加「（傳輸）」 | 邀請可能發生在沒被選取的分頁 |
| V-19 | 3.8 | `Tab` 與 `App` 多了 `last_transfer: Option<Finished>`；`App::sessions_snapshot()` 取代直接呼叫 `Workspace::snapshots()` 產生診斷快照 | P18-02：MCP 要能查到串口連線的傳輸狀態與最近一次的結果 |
| V-21 | 4.8 接收端 | 廢除「送出 ZRINIT 後 1 秒內的 ZRQINIT 忽略」；改為只有 `initial` 內的 ZRQINIT 不重複回應，線路上收到的一律立刻回 | **對真實 lrzsz 才發現**：GNU `sz` 啟動時會清掉輸入，看不到我們搶先送出的 ZRINIT；它隨後送來的 ZRQINIT 被舊規則忽略，雙方各等 10 秒才重送。自家引擎對接測不出來。回歸測試：`receive_answers_a_request_that_follows_an_unseen_zrinit` |
| V-22 | 4.7、4.8 | 本機取消後新增「讀掉並丟棄對方殘留資料流」（`Wire::drain`，安靜 700 毫秒或上限 10 秒），並保留最後一個完整封包之後、不含 ZDLE 的尾段 | **對真實 lrzsz 才發現**：取消 40 MB 下載後，還在路上的數 MB 資料被當成文字倒進終端。只丟不留又會吃掉對方結束後印出的提示字元，所以要邊丟邊解析。回歸測試：`receive_local_cancel_drops_the_stream_and_keeps_what_follows` |
| V-25 | 5.2、5.4 | 終端的複製貼上改為 PuTTY 的作法（選取即複製、右鍵貼上、Ctrl+C／V／X 送控制字元），取代原規格的「選取後 Ctrl+C 複製、Ctrl+V 貼上」；提示文字同步更新 | 使用者實測後明確要求比照 PuTTY（D-13）。原作法下 Ctrl+C 無法中斷遠端程式 |
| V-24 | 5.2 | 工作階段列的鍵盤提示改掛在該列右側的空白區域，不再掛在整列的回應上 | **介面互動測試才發現**：掛在整列時只有滑到元件之間的縫隙才會出現，實際上幾乎觸發不到 |
| V-23 | P13-09 | `test/zmodem_lrzsz.rs` 可用 `TTY_RS_LRZSZ_SZ`／`TTY_RS_LRZSZ_RZ` 指定啟動命令（例如經由 `wsl.exe`），`TTY_RS_LRZSZ_TRACE=1` 會印出每次讀寫的時間；另加兩個內建 `rzsz` 與 GNU lrzsz 互傳的測試 | 讓沒有把 lrzsz 放在 PATH 的機器也能跑；時間追蹤就是找到 V-21 的工具 |
| V-20 | P17-02 | 子程序連線 `ChildLink` 由 `test/zmodem_lrzsz.rs` 抽到 `test/support/child.rs` 共用 | 內建程式的測試也要用 |

新增議題格式：`日期／提出者／問題／重現步驟／證據路徑／影響項目／建議方案／決策`。修改已定決策時保留舊紀錄，另起一列。

---

## 10. 執行紀錄

每筆格式：

```
- <日期> <項目ID> <新狀態>／執行者：…／命令與結束碼：…／新增或修改的測試：…／證據：tmp/verify/<ID>/<序號>/／未完成事項：…
```

- 2026-12-29 文件建立。規劃完成，全部項目 TODO。程式碼尚未修改。已產出：本檔、示意頁 `tmp/ui-mockup.html`。4.10 的黃金向量由獨立 Python 實作（`binascii.crc_hqx`、`zlib.crc32`）算出，其中 Hex ZRINIT 與使用者截圖中真實 lrzsz 的輸出 `B0100000023be50` 相符，Hex ZRPOS(0) 的 `a87c`、Hex ZFIN 的 `022d` 與 lrzsz 常見輸出相符。
- P10-02 基準：分頁 4 的 `terminal_top` = 329.2；分頁 5 的 `terminal_top` = 187.2。
- 2026-12-29 P10-01 DONE／執行者：Claude（主線）／`cargo fmt --check` 0、`cargo clippy … -D warnings` 0、`cargo test …` 0（35 個測試：34 通過、1 個預設略過）、release 建置 0、`ui-smoke.py` 1（見 ISSUE-12，畫面檢查本身通過）／示意頁已複製到 `docs/ui-mockup.html`／證據：`tmp/verify/P10-01/1/`／未完成：未執行完整 `build.sh`（ISSUE-14）。
- 2026-12-29 P10-02 DONE／新增 `--check-ui-tab=N`、`Workspace::fixture_tab()`、JSON 的 `terminal_top` 與 `tab`；`ui-smoke.py` 接受分頁參數並修正 ISSUE-12／分頁 0、4、5 皆 PASS／證據：`tmp/verify/P10-02/1/`。
- 2026-12-29 P11-01 至 P11-06 DONE／新增測試：`ssh_integration_wake_called_for_every_notice`、`app_e2e_poll_budget_drains_flood`、`app_e2e_poll_always_makes_progress`、`terminal_view_batches_ascii_runs`、`terminal_view_keeps_grid_for_wide_cells`、`terminal_view_run_width_matches_grid`、`app_due_throttles`、`app_repaint_interval_follows_activity`／fmt 0、clippy 0、test 0（42 通過、1 略過）／`rg "nodelay: true"` 1 筆、`ssh_client::start(` 在 test 仍 9 筆／與規格的差異：見 ISSUE-13／證據：`tmp/verify/P11/1/`。
- 2026-12-29 P12-01 至 P12-07 DONE／新增檔案 `src/connection_ui.rs`、`src/ssh_form.rs`／新增測試：`connection_summary_formats`、`ssh_tab_title_prefers_custom_name`、`ssh_state_color_table`、`ssh_form_closes_after_connect`／量測：分頁 4 = 73.8（少 255.4）、分頁 5 = 101.4（少 85.8）／P12-04 的過渡作法（表單暫放工作階段列下方）略過，直接做成 P12-06 的視窗／與規格的差異：切換鈕改用 `Button::selected`；尺寸寫成欄×列／證據：`tmp/verify/P12/2/`、`tmp/verify/P12-07/1/checklist.txt`／未完成：ISSUE-16。
- 2026-12-29 P14-01 DONE／新增測試：`session_contract_transfer_commands`、`session_contract_counted_adds_once`／`ssh_client::run` 對三個新命令加上明確的忽略分支。
- 2026-12-29 P13-01 至 P13-08 DONE／由平行分身在獨立工作樹實作，主線合併後自行重跑驗證／新增檔案：`src/zmodem.rs`、`zmodem_detect.rs`、`zmodem_transfer.rs`、`zmodem_send.rs`、`zmodem_receive.rs`、`zmodem_files.rs`、`test/support/zmodem.rs`、`test/zmodem_loopback.rs`／lib 單元測試 37 個（含 ZMODEM 25 個）、`zmodem_loopback` 25 個，全部通過；`zmodem_golden_vectors` 逐位元組比對 17 個向量／與規格的差異：V-01 至 V-09。
- 2026-12-29 P13-09 BLOCKED／`test/zmodem_lrzsz.rs` 已寫好並可編譯（2 個 `#[ignore]` 測試，子程序為 `sz --binary`、`rz --binary`）；`.github/workflows/build.yml` 已加 `lrzsz` 與執行步驟／本機 `whichw.exe sz`、`whichw.exe rz` 皆為 `Command not found`，其餘取得途徑見 ISSUE-06／**尚未對真實 lrzsz 執行過，不得視為已互通**。
- 2026-12-29 P14-02 至 P14-05 DONE／新增檔案：`src/ssh_transfer.rs`、`src/workspace_transfer.rs`、`src/transfer_ui.rs`、`test/ssh_zmodem.rs`／新增測試：`ssh_integration_zmodem_upload`、`…_download`、`…_terminal_is_clean`、`…_counts_once`、`…_cancel_offer_and_transfer`、`…_ignores_input_during_transfer`、`app_e2e_zmodem_upload_through_workspace`、`transfer_summary_table`、`transfer_human_table`、`settings_download_dir_defaults_and_round_trips`／`rg "rfd::FileDialog" src` 只在 `app.rs`（4 處）、`ssh_form.rs`、`transfer_ui.rs`／進度列外觀以截圖確認：`tmp/verify/P14-04/1/tab4.png`／與規格的差異：V-10 至 V-13、V-16 至 V-18。
- 2026-12-29 P15-01 至 P15-03 DONE／新增檔案：`src/worker_transfer.rs`、`src/app_transfer_tests.rs`／新增測試：`raw_zmodem_upload_over_tcp`、`…_download_over_tcp`、`…_bytes_stay_out_of_views`、`…_disabled_without_terminal_mode`、`…_rejected_while_sending`、`…_blocks_send_during_transfer`、`…_cancel`／既有三個 `raw_regression_*` 通過／與規格的差異：V-14、V-15。
- 2026-12-29 P16-01 DONE／README 新增「檔案傳輸（rz／sz）」一節與版面說明，明寫未完成的驗證；`TODO-putty-rust-integration.md` 加 FUT-10 與 DEC-007，既有紀錄未改。
- 2026-12-29 P16-02 DONE／使用者的程式以 `/api/shutdown` 正常關閉（會先存設定），殘留的 WebView 啟動器以 `killw.exe` 結束／`cargo fmt --check` 0、`cargo clippy … -D warnings` 0、`cargo test …` 0：114 通過、3 個預設略過（基線 34 通過，增加 80）；全部測試另連跑 3 次皆通過／`bash build.sh` 0（含 1000 行檢查，最大檔 `test/zmodem_loopback.rs` 840 行）／`ui-smoke.py` 分頁 0、4、5 PASS（分頁 4 = 74.0、分頁 5 = 101.4）／`pack-release.sh --no-build` 0、`package-smoke.py` 0，兩者需 `TTY_RS_PYTHON=C:/Python313/python.exe`（預設的 `python` 是 MSYS 版，取不到 cargo 來源路徑）／`deploy-smoke.py` 的檢查已由 `package-smoke.py` 內含執行（health、狀態、log、MCP 工具）／證據：`tmp/verify/P16-02/1/`。
- 2026-12-29 P16-03 TODO／需要使用者的環境，尚未執行。檢查表 10 條全部未驗；另加 ISSUE-16 的介面互動項目。
- 2026-12-29 使用者被問到如何驗證真實 lrzsz 互通時回覆：「將lrzsz也改成rust版本進來，變成本程式內建功能」→ 新增 P17（D-09）。之後又貼上程式慣例並要求 MCP 能即時查詢各種狀態與 log → 新增 P18（D-10）。
- 2026-12-29 P17-01 至 P17-03 DONE／新增檔案：`src/lrzsz.rs`、`src/rzsz.rs`、`test/rzsz_process.rs`、`test/support/child.rs`／新增測試：`lrzsz_parse_table`、`lrzsz_report_exit_codes`、`lrzsz_program_selection`、`rzsz_sz_process_sends_to_the_engine`、`rzsz_rz_process_receives_from_the_engine`、`rzsz_rz_never_overwrites`、`rzsz_sz_process_to_rz_process`、`rzsz_desktop_program_flags`、`rzsz_usage_errors_and_renamed_program`／`bin/rzsz.exe` 由 `build.sh` 產生並納入封裝；`package-smoke.py` 新增一行 PASS／`Cargo.lock` 未變動／觀察：新連結的執行檔第一次啟動較慢（防毒掃描），`rzsz_process` 曾因此花 17 秒並觸發一次 10 秒重送後成功，之後連跑 6 次皆約 0.45 秒／**界線**：兩端同一套引擎，不能當作與 GNU lrzsz 相容的證據；Linux、macOS 版的 `rzsz` 尚未在本機建置或執行。
- 2026-12-29 P18-01 至 P18-03 DONE／`layout::log_to`、`layout::logs_of`；`rzsz` 寫 `logs/rzsz_YYYYMMDD.log`（開始與結果，不含檔名；沒有 `logs` 資料夾時不建立）／MCP 新增唯讀工具 `list_transfers`，`get_logs` 新增 `program`（`tty-rs`、`rzsz`）；快照的每個工作階段多了 `last_transfer`，串口／TCP 連線的 `transfer` 也會填／新增測試：`layout_log_names_follow_program`、`mcp_list_transfers_and_program_logs`、`transfer_finished_snapshot_has_counts_only`，並在既有 5 個測試加上快照與 log 的斷言／儀表板的工作階段列顯示傳輸狀態／`deploy-smoke.py` 檢查 `list_transfers` 與兩個程式的 log／對執行中的程式實際以 MCP 查詢，回應存於 `tmp/verify/P18-03/1/`（7 個工具全部 `readOnlyHint`）。
- 2026-12-29 P13-09 DONE（原為 BLOCKED）／環境：WSL `dul-ci`（Ubuntu 22.04.5）、GNU lrzsz 0.12.21（`sz (lrzsz) 0.12.21rc`），經 `wsl.exe` 的管線啟動／`cargo test --locked --features webview --test zmodem_lrzsz -- --ignored --test-threads=1`：4 通過（`lrzsz_sz_to_receive_files`、`lrzsz_send_files_to_rz`、`lrzsz_sz_to_builtin_rz`、`builtin_sz_to_lrzsz_rz`）／過程：第一次執行兩個都失敗（暫存檔被 WSL 重啟清掉）；改放工作暫存區後上傳通過、下載內容正確但每個檔案多等 10 秒 → 找到並修正 V-21；之後 31 秒降到 2 秒／真實 `sz` 的第一個輸出與 4.10 的 ZRQINIT 向量逐位元組相同／證據：`tmp/verify/P13-09/1`、`/2`、`/3`。
- 2026-12-29 P16-03 DONE／`cargo test … --test openssh_lrzsz -- --ignored --nocapture --test-threads=1`：2 通過，連續 3 次／過程：第一次執行前四步通過、第五步（中途取消）暴露 V-22；修正時一度把對方的提示字元一起丟掉（本機 `ssh_integration_zmodem_cancel_offer_and_transfer` 因此失敗），改成邊丟邊解析後兩邊都通過／既有的 `openssh_interop_real_server_key_auth_pty_resize_and_exit` 也對同一個 sshd 執行通過／證據：`tmp/verify/P16-03/1/`、`tmp/verify/P13-09/3/`／臨時 sshd 已停止，金鑰、設定、遠端工作資料夾已刪除。
- 2026-12-29 P16-04 TODO／需要人與硬體，內容見該節。**實體串口的 rz/sz 沒有任何實測證據。**
- 2026-12-29 P19-01、P19-02、P19-03 DONE／來源：使用者實測回報（D-13）／新增 `src/terminal_select.rs`、`src/terminal_input_tests.rs`，修改 `src/terminal_view.rs`、`src/workspace_ui.rs`、`src/ui.rs`、`src/ui_tests.rs`、`src/app_tests.rs`、`README.md`／`cargo fmt --check` 0、`cargo clippy … -D warnings` 0、`cargo test …` 0（143 通過、8 個預設略過）、`bash build.sh` 0、`pack-release.sh --no-build` 0／證據：`tmp/verify/enter-key/1/`、`tmp/verify/P19/1/`／重建時程式裡有一條 Ready 的 SSH 連線，經 `/api/shutdown` 關閉後已用新版重新啟動，使用者需要重新連線／等使用者以新版再次實測。
- 2026-12-29 P20-01、P20-02 DONE，P20-03 TODO／新增 `build_icon.rs`、`src/desktop_entry.rs`，修改 `build.rs`、`src/launcher.rs`、`src/lib.rs`、`build.sh`、`check-source-lines.ps1`、`test/package-smoke.py`、`.gitignore`、`README.md`／`cargo fmt --check` 0、`cargo clippy … -D warnings` 0、`cargo test …` 0（147 通過、8 個預設略過）、`bash build.sh` 0、`pack-release.sh --no-build` 0、`package-smoke.py` 0／證據：`tmp/verify/icon/1/`、`tmp/verify/desktop/1/`、`tmp/verify/launcher-icon/1/`／重建時又關閉了一條 Ready 的 SSH 連線，已用新版重新啟動。
- 2026-12-29 發布（D-14）／提交 `1e3bf47` 推送到 `origin/main`（104 個檔案）／預發布 `v0.1.0`，標籤指向該提交，附件：`tty-rs-0.1.0-windows-x86_64.tar.gz`（10,875,918 位元組）與 `SHA256SUMS.txt`／封裝沒有重建：`bin/` 與最新編譯結果逐位元組相同，封裝時間晚於最後一次原始碼變更／提交前移除了一個 04:58 留下、0 位元組、沒有對應程序的過期 `.git/index.lock`／Linux 與 macOS 的封裝要等這次推送觸發的 CI 結果；上一次 CI（變更之前）是 Windows、Linux 通過，macOS 被取消。
- 2026-12-29 發布後的 CI（執行 52411400212，提交 `1e3bf47`）／Windows 通過、macOS 通過（上一次是被取消）、Linux 失敗在「Independent OpenSSH interoperability」／Linux 上 `openssh_interop` 與 `openssh_terminal_echo_bulk_output_and_full_screen_programs` 通過，兩個 lrzsz 測試失敗：傳輸本身都完成（120 MB 下載 10.0 MiB/s、上傳 16.3 MiB/s），但緊接著打的 shell 指令沒有執行／原因：`rz`／`sz` 結束時會清掉終端的待讀輸入，CI 機器較慢，測試的下一行指令在它們真正結束前送達而被丟棄。這是測試的時序假設，不是傳輸錯誤／修正：`test/openssh_lrzsz.rs` 的 `shell()` 先以可重送的探測確認 shell 已在讀取輸入（`ready()`）；取消後的終端輸出上限由 4 KiB 放寬為 64 KiB（CI 的提示字元帶有很長的 OSC 序列）／本機對真實 OpenSSH 與 lrzsz 連跑 3 次通過（`tmp/verify/ci-fix/1/`）。
- 2026-12-29 P16-04 等待使用者回報（狀態仍為 TODO）／依 D-12：實體串口、原生視窗、畫面觀感、使用者主機由使用者實測；提交與 CI 由使用者自行處理。執行者這邊沒有待辦，收到回報後更新本節與檢查表。
- 2026-12-29 P16-04 部分完成（狀態仍為 TODO）／新增 `src/ui_tests.rs`（5 個測試）、`raw_zmodem_cancel_button_in_the_status_bar`、`app_e2e_zmodem_cancel_button_on_the_ssh_tab`、`openssh_lrzsz_large_file_round_trip`；中途取消改為 120 MB／對真實 lrzsz：`openssh_lrzsz` 3 個測試連跑 3 次通過、`zmodem_lrzsz` 4 個通過、`openssh_interop` 通過／找到並修正 V-24／最終關卡：fmt 0、clippy 0、`cargo test` 0（連跑 2 次，135 通過、8 個預設略過且皆已對真實環境執行通過）、`build.sh` 0、封裝與 `package-smoke.py` 0、`ui-smoke.py` 三個分頁 PASS／證據：`tmp/verify/P16-04/1/`、`tmp/verify/final/3/`／MCP `list_ports` 回報 COM1、COM10，未對其送出任何資料／臨時 sshd 再次啟動、測後已停止並清除。
- 2026-12-29 最終關卡（含 V-21、V-22 與真實 lrzsz 測試）／`cargo fmt --check` 0、`cargo clippy … -D warnings` 0、`cargo test …` 0（連跑 2 次）：128 通過、7 個預設略過（其中 6 個 lrzsz／OpenSSH 測試已另外對真實環境執行通過，1 個既有 OpenSSH 測試同樣通過）／`bash build.sh` 0、`pack-release.sh --no-build` 0、`package-smoke.py` 0（7 行 PASS）、`ui-smoke.py` 分頁 0、4、5 PASS／證據：`tmp/verify/final/2/`。
- 2026-12-29 最終關卡（含 P17、P18）／`cargo fmt --check` 0、`cargo clippy … -D warnings` 0、`cargo test …` 0：126 通過、3 個預設略過（基線 34 通過）／`bash build.sh` 0、`pack-release.sh --no-build` 0、`package-smoke.py` 0、`ui-smoke.py` 分頁 0、4、5 PASS／證據：`tmp/verify/P18/1/`。
