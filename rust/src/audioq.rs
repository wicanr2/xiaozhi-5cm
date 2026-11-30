//! 有界佇列：下行語音從 WebSocket task（C 建立的 task）與網路執行緒送給播放執行緒。
//!
//! 不用 `std::sync::mpsc::sync_channel`。它的有界 channel 在接收端剛取走一個位置、還沒把位置
//! 標記為空出時，送出端會在 `try_send` 裡原地空轉（`Backoff::spin_light`），而且不讓出 CPU。
//! C3 只有一顆核心，WebSocket task 的優先權又比播放執行緒高：播放執行緒停在那一步就再也輪不到，
//! 兩邊卡死，task watchdog 每 5 秒觸發一次（2026-11-30 實測，見 docs/08）。
//!
//! 這裡用 Mutex + Condvar。ESP-IDF 的 pthread mutex 是有優先權繼承的 FreeRTOS mutex；
//! 送出端只做上鎖、放入、通知，不會阻塞，也不會替 C task 建立 std 的 `Thread` 物件（見 docs/05「記憶體洩漏」）。
//! 所有送出端都 drop 後，接收端把剩下的取完就收到 `None`，與原本 channel 關閉的行為相同。

use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex},
};

struct State<T> {
    q: VecDeque<T>,
    cap: usize,
    senders: usize,
    rx_alive: bool,
}

struct Chan<T> {
    m: Mutex<State<T>>,
    cv: Condvar,
}

pub struct Tx<T>(Arc<Chan<T>>);
pub struct Rx<T>(Arc<Chan<T>>);

pub enum TrySendError<T> {
    /// 佇列滿了，原物奉還
    Full(T),
    /// 接收端已經不在
    Disconnected,
}

pub fn bounded<T>(cap: usize) -> (Tx<T>, Rx<T>) {
    let c = Arc::new(Chan {
        m: Mutex::new(State { q: VecDeque::with_capacity(cap), cap, senders: 1, rx_alive: true }),
        cv: Condvar::new(),
    });
    (Tx(c.clone()), Rx(c))
}

impl<T> Tx<T> {
    pub fn try_send(&self, v: T) -> Result<(), TrySendError<T>> {
        let mut s = self.0.m.lock().unwrap_or_else(|e| e.into_inner());
        if !s.rx_alive {
            return Err(TrySendError::Disconnected);
        }
        if s.q.len() >= s.cap {
            return Err(TrySendError::Full(v));
        }
        s.q.push_back(v);
        drop(s);
        self.0.cv.notify_one();
        Ok(())
    }
}

impl<T> Clone for Tx<T> {
    fn clone(&self) -> Self {
        self.0.m.lock().unwrap_or_else(|e| e.into_inner()).senders += 1;
        Tx(self.0.clone())
    }
}

impl<T> Drop for Tx<T> {
    fn drop(&mut self) {
        let mut s = self.0.m.lock().unwrap_or_else(|e| e.into_inner());
        s.senders -= 1;
        if s.senders == 0 {
            drop(s);
            self.0.cv.notify_all();
        }
    }
}

impl<T> Rx<T> {
    /// 等下一個；所有送出端都不在且佇列空了就回 None
    pub fn recv(&self) -> Option<T> {
        let mut s = self.0.m.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(v) = s.q.pop_front() {
                return Some(v);
            }
            if s.senders == 0 {
                return None;
            }
            s = self.0.cv.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl<T> Drop for Rx<T> {
    fn drop(&mut self) {
        let mut s = self.0.m.lock().unwrap_or_else(|e| e.into_inner());
        s.rx_alive = false;
        s.q.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{thread, time::Duration};

    #[test]
    fn bounded_and_fifo() {
        let (tx, rx) = bounded(2);
        assert!(tx.try_send(1).is_ok());
        assert!(tx.try_send(2).is_ok());
        assert!(matches!(tx.try_send(3), Err(TrySendError::Full(3))));
        assert_eq!(rx.recv(), Some(1));
        assert!(tx.try_send(3).is_ok());
        assert_eq!(rx.recv(), Some(2));
        assert_eq!(rx.recv(), Some(3));
    }

    #[test]
    fn closes_after_last_sender() {
        let (tx, rx) = bounded(4);
        let tx2 = tx.clone();
        tx.try_send(7).ok();
        drop(tx);
        tx2.try_send(8).ok();
        drop(tx2);
        assert_eq!(rx.recv(), Some(7));
        assert_eq!(rx.recv(), Some(8));
        assert_eq!(rx.recv(), None);
    }

    #[test]
    fn disconnected_when_receiver_gone() {
        let (tx, rx) = bounded::<u8>(1);
        drop(rx);
        assert!(matches!(tx.try_send(1), Err(TrySendError::Disconnected)));
    }

    #[test]
    fn blocking_recv_wakes_on_send_and_close() {
        let (tx, rx) = bounded(1);
        let h = thread::spawn(move || {
            let mut got = vec![];
            while let Some(v) = rx.recv() {
                got.push(v);
            }
            got
        });
        for i in 0..100 {
            let mut v = i;
            loop {
                match tx.try_send(v) {
                    Ok(()) => break,
                    Err(TrySendError::Full(x)) => {
                        v = x;
                        thread::sleep(Duration::from_millis(1));
                    }
                    Err(TrySendError::Disconnected) => panic!("receiver gone"),
                }
            }
        }
        drop(tx);
        assert_eq!(h.join().unwrap(), (0..100).collect::<Vec<_>>());
    }
}
