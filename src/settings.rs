use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Preset {
    pub enabled: bool,
    pub name: String,
    pub text: String,
    pub hex: bool,
    pub order: i32,
    pub delay: u64,
}

impl Default for Preset {
    fn default() -> Self {
        Self {
            enabled: false,
            name: "新指令".into(),
            text: String::new(),
            hex: false,
            order: 1,
            delay: 1000,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Settings {
    pub mode: String,
    pub local_address: String,
    pub remote_address: String,
    pub port: String,
    pub baud: String,
    pub data_bits: String,
    pub parity: String,
    pub stop_bits: String,
    pub flow: String,
    pub dtr: bool,
    pub rts: bool,
    pub rx_hex: bool,
    pub tx_hex: bool,
    pub crlf: bool,
    pub timestamp: bool,
    pub pinned: bool,
    pub interval: u64,
    pub checksum: usize,
    pub checksum_first: usize,
    pub checksum_trailer: usize,
    pub draft: String,
    pub presets: Vec<Preset>,
    /// Folder last chosen for ZMODEM downloads; empty until the first download.
    pub download_dir: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: "Serial".into(),
            local_address: "0.0.0.0:777".into(),
            remote_address: "127.0.0.1:777".into(),
            port: String::new(),
            baud: "115200".into(),
            data_bits: "8".into(),
            parity: "None".into(),
            stop_bits: "One".into(),
            flow: "None".into(),
            dtr: false,
            rts: false,
            rx_hex: false,
            tx_hex: false,
            crlf: false,
            timestamp: false,
            pinned: false,
            interval: 1000,
            checksum: 0,
            checksum_first: 1,
            checksum_trailer: 0,
            draft: String::new(),
            presets: vec![],
            download_dir: String::new(),
        }
    }
}

fn app_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

impl Settings {
    pub fn path() -> PathBuf {
        crate::layout::root().join("etc/settings.json")
    }

    pub fn read() -> Result<Self, String> {
        let path = Self::path();
        let mut settings = if path.exists() {
            serde_json::from_slice::<Self>(&fs::read(&path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?
        } else {
            let previous = app_data().join("SerialAssistantRust/settings.json");
            let legacy = app_data().join("SerialAssistantUTF8/settings.xml");
            if previous.exists() {
                serde_json::from_slice::<Self>(&fs::read(previous).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?
            } else if legacy.exists() {
                Self::read_legacy(&fs::read_to_string(legacy).map_err(|e| e.to_string())?)?
            } else {
                Self::default()
            }
        };
        settings.normalize();
        Ok(settings)
    }

    pub fn read_legacy(xml: &str) -> Result<Self, String> {
        // XmlSerializer represents a list as <Presets><Preset>...</Preset></Presets>.
        #[derive(Deserialize, Default)]
        struct Rows {
            #[serde(rename = "Preset", default)]
            rows: Vec<Preset>,
        }
        #[derive(Deserialize)]
        struct Wrapper {
            #[serde(rename = "Presets", default)]
            presets: Rows,
        }
        let wrapper: Wrapper = quick_xml::de::from_str(xml).map_err(|e| e.to_string())?;
        // Remove only the list when reading scalar settings; deserialize its rows separately.
        let mut reader = quick_xml::Reader::from_str(xml);
        let mut writer = quick_xml::Writer::new(Vec::new());
        let mut skip = 0usize;
        loop {
            use quick_xml::events::Event;
            let event = reader.read_event().map_err(|e| e.to_string())?;
            match &event {
                Event::Eof => break,
                Event::Start(e) if e.name().as_ref() == b"Presets" => {
                    skip = 1;
                    continue;
                }
                Event::Start(_) if skip > 0 => {
                    skip += 1;
                    continue;
                }
                Event::End(_) if skip > 0 => {
                    skip -= 1;
                    continue;
                }
                _ if skip > 0 => continue,
                _ => writer.write_event(event).map_err(|e| e.to_string())?,
            }
        }
        let bytes = writer.into_inner();
        let mut result: Self =
            quick_xml::de::from_reader(bytes.as_slice()).map_err(|e| e.to_string())?;
        result.presets = wrapper.presets.rows;
        result.normalize();
        Ok(result)
    }

    pub fn normalize(&mut self) {
        self.interval = self.interval.clamp(10, 3_600_000);
        self.checksum = self.checksum.min(3);
        self.checksum_first = self.checksum_first.clamp(1, 1_000_000);
        self.checksum_trailer = self.checksum_trailer.min(1_000_000);
    }

    pub fn write(&self) -> Result<(), String> {
        let path = Self::path();
        fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        let temporary = path.with_extension(format!("json.{}.tmp", std::process::id()));
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&temporary, bytes).map_err(|e| e.to_string())?;
        // ReplaceFile/MoveFileEx keeps the previous settings intact if replacement fails.
        #[cfg(windows)]
        {
            use windows_sys::Win32::Storage::FileSystem::{
                MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
            };
            let src: Vec<u16> = temporary.as_os_str().encode_wide().chain(Some(0)).collect();
            let dst: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            use std::os::windows::ffi::OsStrExt;
            if unsafe {
                MoveFileExW(
                    src.as_ptr(),
                    dst.as_ptr(),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
            } == 0
            {
                return Err(std::io::Error::last_os_error().to_string());
            }
        }
        #[cfg(not(windows))]
        fs::rename(&temporary, &path).map_err(|e| e.to_string())?;
        crate::layout::log("Settings saved");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migrate_csharp_xml_and_json_round_trip() {
        let xml = r#"<?xml version="1.0"?><Settings><Port>COM7</Port><Baud>9600</Baud><RxHex>true</RxHex><ChecksumFirst>0</ChecksumFirst><Presets><Preset><Enabled>true</Enabled><Name>繁體</Name><Text>13 FF</Text><Hex>true</Hex><Order>3</Order><Delay>200</Delay></Preset></Presets></Settings>"#;
        let s = Settings::read_legacy(xml).unwrap();
        assert_eq!(s.port, "COM7");
        assert!(s.rx_hex);
        assert_eq!(s.checksum_first, 1);
        assert_eq!(s.presets[0].name, "繁體");
        assert!(s.presets[0].enabled);
        let copy: Settings = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert_eq!(copy.presets[0].delay, 200);
    }
    #[test]
    fn settings_download_dir_defaults_and_round_trips() {
        // A settings file written before the field existed still loads.
        let old: Settings = serde_json::from_str(r#"{"Port":"COM3","Baud":"9600"}"#).unwrap();
        assert_eq!(old.port, "COM3");
        assert_eq!(old.download_dir, "");
        let s = Settings {
            download_dir: "C:/下載/收件".into(),
            ..Default::default()
        };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"DownloadDir\""));
        let copy: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(copy.download_dir, "C:/下載/收件");
    }
}
