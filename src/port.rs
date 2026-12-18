//! Windows serial settings are applied directly so Mark/Space parity, 1.5 stop
//! bits and combined hardware/software flow control remain available.
use crate::settings::Settings;
use std::{
    fs::File,
    io::{self, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle},
    ptr,
};
use windows_sys::Win32::{
    Devices::Communication::*,
    Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{CreateFileW, OPEN_EXISTING, QueryDosDeviceW},
};

pub fn available() -> io::Result<Vec<String>> {
    let mut size = 32768;
    let data = loop {
        let mut buffer = vec![0u16; size];
        let count = unsafe { QueryDosDeviceW(ptr::null(), buffer.as_mut_ptr(), size as u32) };
        if count != 0 {
            buffer.truncate(count as usize);
            break buffer;
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(122) || size >= 1024 * 1024 {
            return Err(error);
        }
        size *= 2;
    };
    let mut ports: Vec<String> = data
        .split(|b| *b == 0)
        .filter_map(|s| {
            let name = String::from_utf16_lossy(s);
            name.strip_prefix("COM")
                .and_then(|n| n.parse::<u32>().ok())
                .map(|_| name)
        })
        .collect();
    ports.sort_by_key(|s| s[3..].parse::<u32>().unwrap_or(0));
    Ok(ports)
}

pub struct Port {
    file: File,
    hardware: bool,
}

fn checked(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

impl Port {
    pub fn open(s: &Settings) -> Result<Self, String> {
        let rate = s
            .baud
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or("鮑率需要輸入正整數。")?;
        if s.port.trim().is_empty() {
            return Err("請先選擇串列埠。".into());
        }
        let bits = match s.data_bits.as_str() {
            "5" => 5,
            "6" => 6,
            "7" => 7,
            "8" => 8,
            _ => return Err("資料位元無效。".into()),
        };
        let parity = match s.parity.as_str() {
            "None" => NOPARITY,
            "Odd" => ODDPARITY,
            "Even" => EVENPARITY,
            "Mark" => MARKPARITY,
            "Space" => SPACEPARITY,
            _ => return Err("同位檢查無效。".into()),
        };
        let stop = match s.stop_bits.as_str() {
            "One" => ONESTOPBIT,
            "OnePointFive" => ONE5STOPBITS,
            "Two" => TWOSTOPBITS,
            _ => return Err("停止位元無效。".into()),
        };
        let (hardware, software) = match s.flow.as_str() {
            "None" => (false, false),
            "XOnXOff" => (false, true),
            "RequestToSend" => (true, false),
            "RequestToSendXOnXOff" => (true, true),
            _ => return Err("流量控制無效。".into()),
        };
        let name: Vec<u16> = format!("\\\\.\\{}", s.port.trim())
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                ptr::null(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error().to_string());
        }
        // File owns the handle immediately, including all error paths below.
        let file = unsafe { File::from_raw_handle(handle) };
        let result = (|| -> io::Result<()> {
            let mut dcb = DCB {
                DCBlength: std::mem::size_of::<DCB>() as u32,
                ..Default::default()
            };
            checked(unsafe { GetCommState(handle, &mut dcb) })?;
            dcb.BaudRate = rate;
            dcb.ByteSize = bits;
            dcb.Parity = parity;
            dcb.StopBits = stop;
            // fBinary, fParity, fOutxCtsFlow, fDtrControl, fTXContinueOnXoff,
            // fOutX, fInX, fRtsControl. Clear error/null/DSR filtering flags.
            dcb._bitfield = 1
                | (u32::from(parity != NOPARITY) << 1)
                | (u32::from(hardware) << 2)
                | (u32::from(s.dtr) << 4)
                | (1 << 7)
                | (u32::from(software) << 8)
                | (u32::from(software) << 9)
                | ((if hardware { 2 } else { u32::from(s.rts) }) << 12);
            dcb.XonChar = 0x11;
            dcb.XoffChar = 0x13;
            dcb.XonLim = 1024;
            dcb.XoffLim = 1024;
            checked(unsafe { SetupComm(handle, 65536, 65536) })?;
            checked(unsafe { SetCommState(handle, &dcb) })?;
            let timeouts = COMMTIMEOUTS {
                ReadIntervalTimeout: u32::MAX,
                ReadTotalTimeoutMultiplier: 0,
                ReadTotalTimeoutConstant: 0,
                WriteTotalTimeoutMultiplier: 0,
                WriteTotalTimeoutConstant: 350,
            };
            checked(unsafe { SetCommTimeouts(handle, &timeouts) })?;
            Ok(())
        })();
        result.map_err(|e| e.to_string())?;
        Ok(Self { file, hardware })
    }

    pub fn signals(&mut self, dtr: bool, rts: bool) -> io::Result<()> {
        let handle = self.file.as_raw_handle();
        checked(unsafe { EscapeCommFunction(handle, if dtr { SETDTR } else { CLRDTR }) })?;
        if !self.hardware {
            checked(unsafe { EscapeCommFunction(handle, if rts { SETRTS } else { CLRRTS }) })?;
        }
        Ok(())
    }

    pub fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.file.read(bytes)
    }
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.file.write(bytes)
    }
    pub fn output_empty(&self) -> io::Result<bool> {
        let mut errors = 0;
        let mut status = COMSTAT::default();
        checked(unsafe { ClearCommError(self.file.as_raw_handle(), &mut errors, &mut status) })?;
        if errors != 0 {
            return Err(io::Error::other(format!(
                "串列埠通訊錯誤 0x{errors:X}（溢位／同位／訊框錯誤）"
            )));
        }
        Ok(status.cbOutQue == 0)
    }
}
