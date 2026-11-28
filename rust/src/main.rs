//! 小又 Rust 韌體。R0：工具鏈驗證，開機後每 5 秒印出 free heap。
use esp_idf_svc::sys;

fn main() {
    sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();
    log::info!("小又 Rust R0 hello");
    loop {
        // SAFETY: 純查詢函式，無副作用
        let (free, min) = unsafe { (sys::esp_get_free_heap_size(), sys::esp_get_minimum_free_heap_size()) };
        log::info!("free heap {free} min {min}");
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
}
