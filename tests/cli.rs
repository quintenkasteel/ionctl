use image::{Rgb, RgbImage};
use std::{fs, process::Command};
#[test]
fn offline_cli_roundtrip() {
    let dir = std::env::temp_dir().join(format!("ionctl-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("input.png");
    let preview = dir.join("preview.png");
    let raw = dir.join("pixels.raw");
    RgbImage::from_pixel(480, 480, Rgb([255, 0, 0]))
        .save(&source)
        .unwrap();
    let cli = env!("CARGO_BIN_EXE_ionctl");
    assert!(
        Command::new(cli)
            .arg("render")
            .arg(&source)
            .arg(&preview)
            .arg("--rotate=-12")
            .status()
            .unwrap()
            .success()
    );
    let img = image::open(&preview).unwrap().to_rgb8();
    assert_eq!(img.dimensions(), (480, 480));
    assert_eq!(*img.get_pixel(240, 240), Rgb([255, 0, 0]));
    assert!(
        Command::new(cli)
            .arg("encode")
            .arg(&source)
            .arg(&raw)
            .status()
            .unwrap()
            .success()
    );
    let bytes = fs::read(&raw).unwrap();
    assert_eq!(bytes.len(), 460800);
    assert_eq!(&bytes[..2], &[0, 248]);
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn invalid_controls_fail_before_usb() {
    let cli = env!("CARGO_BIN_EXE_ionctl");
    let out = Command::new(cli)
        .args(["display", "rotate", "12"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("quarter turns"));
    let out = Command::new(cli)
        .args(["display", "brightness", "101"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("0..100"));
}
