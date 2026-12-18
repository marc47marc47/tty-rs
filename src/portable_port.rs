use crate::settings::Settings;
use serialport::{DataBits, FlowControl, Parity, StopBits};
use std::{io, time::Duration};
pub struct Port {
    inner: Box<dyn serialport::SerialPort>,
    hardware: bool,
}
pub fn available() -> io::Result<Vec<String>> {
    serialport::available_ports()
        .map(|ports| ports.into_iter().map(|p| p.port_name).collect())
        .map_err(io::Error::other)
}
impl Port {
    pub fn open(s: &Settings) -> Result<Self, String> {
        let bits = match s.data_bits.as_str() {
            "5" => DataBits::Five,
            "6" => DataBits::Six,
            "7" => DataBits::Seven,
            "8" => DataBits::Eight,
            _ => return Err("資料位元無效。".into()),
        };
        let parity = match s.parity.as_str() {
            "None" => Parity::None,
            "Odd" => Parity::Odd,
            "Even" => Parity::Even,
            _ => return Err("此平台未提供固定 1／0 同位檢查；請選擇無、奇數或偶數。".into()),
        };
        let stop = match s.stop_bits.as_str() {
            "One" => StopBits::One,
            "Two" => StopBits::Two,
            _ => return Err("此平台未提供 1.5 停止位元。".into()),
        };
        let flow = match s.flow.as_str() {
            "None" => FlowControl::None,
            "XOnXOff" => FlowControl::Software,
            "RequestToSend" => FlowControl::Hardware,
            _ => return Err("此平台未提供混合硬體／軟體流控。".into()),
        };
        let baud = s
            .baud
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or("鮑率無效。")?;
        let mut inner = serialport::new(&s.port, baud)
            .data_bits(bits)
            .parity(parity)
            .stop_bits(stop)
            .flow_control(flow)
            .timeout(Duration::from_millis(10))
            .open()
            .map_err(|e| e.to_string())?;
        inner
            .write_data_terminal_ready(s.dtr)
            .map_err(|e| e.to_string())?;
        if flow != FlowControl::Hardware {
            inner
                .write_request_to_send(s.rts)
                .map_err(|e| e.to_string())?;
        }
        Ok(Self {
            inner,
            hardware: flow == FlowControl::Hardware,
        })
    }
    pub fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match self.inner.read(bytes) {
            Err(e) if e.kind() == io::ErrorKind::TimedOut => Ok(0),
            r => r,
        }
    }
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.inner.write(bytes)
    }
    pub fn output_empty(&self) -> io::Result<bool> {
        self.inner
            .bytes_to_write()
            .map(|n| n == 0)
            .map_err(io::Error::other)
    }
    pub fn signals(&mut self, dtr: bool, rts: bool) -> io::Result<()> {
        self.inner
            .write_data_terminal_ready(dtr)
            .map_err(io::Error::other)?;
        if !self.hardware {
            self.inner
                .write_request_to_send(rts)
                .map_err(io::Error::other)?;
        }
        Ok(())
    }
}
