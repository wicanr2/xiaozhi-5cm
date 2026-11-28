//! 錄音模式：裝置在 TCP 9000 埠等待，筆電連上後即時送出 16 kHz 16-bit 單聲道 PCM（little-endian），
//! 斷線就停。給喚醒詞訓練收集真人樣本用（tools/kws/record_device.py）。

use std::{
    io::Write,
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
};

use anyhow::Result;
use log::{info, warn};

pub const PORT: u16 = 9000;

#[derive(Clone, Default)]
pub struct Recorder {
    client: Arc<Mutex<Option<TcpStream>>>,
}

impl Recorder {
    pub fn spawn() -> Result<Self> {
        let rec = Self::default();
        let client = rec.client.clone();
        let listener = TcpListener::bind(("0.0.0.0", PORT))?;
        std::thread::Builder::new().name("record".into()).stack_size(4096).spawn(move || {
            for stream in listener.incoming().flatten() {
                info!("錄音連線：{:?}", stream.peer_addr());
                let _ = stream.set_nodelay(true);
                *client.lock().unwrap() = Some(stream);
            }
        })?;
        info!("錄音模式在 TCP {PORT} 埠等待");
        Ok(rec)
    }

    pub fn active(&self) -> bool {
        self.client.lock().map(|c| c.is_some()).unwrap_or(false)
    }

    pub fn send(&self, pcm16k: &[i16]) {
        let mut guard = self.client.lock().unwrap();
        let Some(stream) = guard.as_mut() else { return };
        let bytes: Vec<u8> = pcm16k.iter().flat_map(|s| s.to_le_bytes()).collect();
        if stream.write_all(&bytes).is_err() {
            warn!("錄音連線中斷");
            *guard = None;
        }
    }
}
