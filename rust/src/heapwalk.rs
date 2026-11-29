//! 診斷用：列出 heap 裡所有使用中的區塊（位址、大小、開頭 8 bytes），在主機上比對多輪對話的差異找洩漏。
//! `device.env` 設 `HEAP_WALK=1` 才會執行；每次對話結束 30 秒後與開機待機後各列一次。
//!
//! 走訪時 heap 被鎖住，回呼裡不能配置記憶體，所以先配好固定大小的陣列，走完再印。

use core::ffi::c_void;

use esp_idf_svc::sys;
use log::info;

#[derive(Clone, Copy)]
struct Block {
    ptr: u32,
    size: u32,
    head: [u8; 8],
}

struct Walk {
    buf: *mut Block,
    cap: usize,
    n: usize,
    skipped: usize,
}

unsafe extern "C" fn walker(_heap: sys::walker_heap_into_t, b: sys::walker_block_info_t, ud: *mut c_void) -> bool {
    // SAFETY: ud 是 dump() 傳入的 &mut Walk，走訪期間有效
    let w = unsafe { &mut *(ud as *mut Walk) };
    if !b.used || b.ptr as *mut Block == w.buf {
        return true;
    }
    if w.n < w.cap {
        let mut head = [0u8; 8];
        // SAFETY: 區塊使用中且至少 b.size bytes
        unsafe { core::ptr::copy_nonoverlapping(b.ptr as *const u8, head.as_mut_ptr(), b.size.min(8)) };
        // SAFETY: n < cap，buf 有 cap 個空位
        unsafe { w.buf.add(w.n).write(Block { ptr: b.ptr as u32, size: b.size as u32, head }) };
        w.n += 1;
    } else {
        w.skipped += 1;
    }
    true
}

pub fn dump(tag: &str) {
    let mut v: Vec<Block> = Vec::with_capacity(900);
    let mut w = Walk { buf: v.as_mut_ptr(), cap: v.capacity(), n: 0, skipped: 0 };
    // SAFETY: walker 不配置記憶體；w 在呼叫期間有效
    unsafe {
        sys::heap_caps_walk(sys::MALLOC_CAP_8BIT, Some(walker), &mut w as *mut Walk as *mut c_void);
        v.set_len(w.n);
    }
    let total: u32 = v.iter().map(|b| b.size).sum();
    info!("[walk] {tag} 開始：{} 塊，共 {total} bytes，未記錄 {} 塊", w.n, w.skipped);
    for b in &v {
        let h = b.head;
        println!(
            "W {:08x} {:5} {:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            b.ptr, b.size, h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]
        );
    }
    info!("[walk] {tag} 結束");
}

