//! 屏幕捕获冒烟测试（需要可用的桌面会话）。

#[test]
fn captures_primary_monitor() {
    match cr_ocr_lib::formats::screen::capture_monitor_at(Some((10, 10))) {
        Ok(shot) => {
            println!("monitor {}x{} scale={} image={}x{}", shot.width, shot.height, shot.scale, shot.image.width(), shot.image.height());
            assert!(shot.image.width() > 0 && shot.image.height() > 0);
            let cropped = cr_ocr_lib::formats::screen::crop(&shot.image, 10, 10, 100, 50).unwrap();
            assert_eq!(cropped.width(), 100);
        }
        Err(e) => {
            eprintln!("跳过截屏测试：{e}");
        }
    }
}
