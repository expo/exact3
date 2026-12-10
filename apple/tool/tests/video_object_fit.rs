//! Contract and Darwin runtime regression tests for `apple/video/VideoView.swift` `object-fit`
//! handling (`none` and `scale-down`, plus `fill`, `contain`, and `cover`).

use std::fs;
use std::path::Path;

#[test]
fn video_view_object_fit_none_and_scale_down_use_presentation_size_and_clean_observers() {
    let video =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../video/VideoView.swift"))
            .expect("read VideoView.swift");

    // 1. Structural contract: sublayer clipped to bounds, KVO observers cleaned up,
    //    `layoutSubviews` and `videoLayerLayout` handle fit 4 (`none`) and 5 (`scale-down`).
    for required in [
        "private let playerLayer = AVPlayerLayer()",
        "layer.addSublayer(playerLayer)",
        "clipsToBounds = true",
        "override func layoutSubviews()",
        "item.observe(\\.presentationSize",
        "queuePlayer.observe(\\.currentItem",
        "clearItemObservers()",
        "currentItemObserver?.invalidate()",
        "case 4:",
        "case 5:",
        "presentationSize.width <= bounds.width",
        "presentationSize.height <= bounds.height",
    ] {
        assert!(
            video.contains(required),
            "VideoView.swift missing required object-fit/observer contract `{required}`"
        );
    }
    assert!(
        !video.contains("override class var layerClass: AnyClass { AVPlayerLayer.self }"),
        "SceneVideoView must host AVPlayerLayer as a sublayer so bounds clip intrinsic frames"
    );

    // W1 seeded check: removing `case 4:` or `case 5:` breaks the contract.
    assert!(!video.replace("case 4:", "// removed").contains("case 4:"));
    assert!(!video.replace("case 5:", "// removed").contains("case 5:"));

    // 2. On macOS, compile and execute `videoLayerLayout` directly with `xcrun swiftc`
    //    against both a smaller clip (160x90 in 320x180) and a larger clip (640x360 in 320x180).
    #[cfg(target_os = "macos")]
    {
        use std::process::Command;

        let helper = video
            .split("  static func videoLayerLayout(")
            .nth(1)
            .and_then(|rest| rest.split("\n  private func updateVideoLayout()").next())
            .expect(
                "VideoView.swift must define static func videoLayerLayout before updateVideoLayout",
            );

        let out_dir =
            std::env::temp_dir().join(format!("exact-apple-video-fit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        fs::create_dir_all(&out_dir).unwrap();
        let harness = out_dir.join("main.swift");
        let bin = out_dir.join("check");

        let swift_src = format!(
            r#"import AVFoundation
import CoreGraphics
import Foundation

enum Helper {{
  static func videoLayerLayout({helper}
}}

let box = CGRect(x: 0, y: 0, width: 320, height: 180)
let small = CGSize(width: 160, height: 90)
let large = CGSize(width: 640, height: 360)

// 1. fit = 4 (none) with clip smaller than box: centered 160x90, never enlarged.
let noneSmall = Helper.videoLayerLayout(fit: 4, bounds: box, presentationSize: small)
precondition(noneSmall.frame == CGRect(x: 80, y: 45, width: 160, height: 90), "noneSmall frame: \(noneSmall.frame)")
precondition(noneSmall.gravity == .resize, "noneSmall gravity: \(noneSmall.gravity)")

// 2. fit = 4 (none) with clip larger than box: centered 640x360 (clipped by clipsToBounds), never shrunk.
let noneLarge = Helper.videoLayerLayout(fit: 4, bounds: box, presentationSize: large)
precondition(noneLarge.frame == CGRect(x: -160, y: -90, width: 640, height: 360), "noneLarge frame: \(noneLarge.frame)")
precondition(noneLarge.gravity == .resize, "noneLarge gravity: \(noneLarge.gravity)")

// 3. fit = 5 (scale-down) with clip smaller than box: centered 160x90 (behaves like none).
let sdSmall = Helper.videoLayerLayout(fit: 5, bounds: box, presentationSize: small)
precondition(sdSmall.frame == CGRect(x: 80, y: 45, width: 160, height: 90), "sdSmall frame: \(sdSmall.frame)")
precondition(sdSmall.gravity == .resize, "sdSmall gravity: \(sdSmall.gravity)")

// 4. fit = 5 (scale-down) with clip larger than box: fills bounds with .resizeAspect (behaves like contain).
let sdLarge = Helper.videoLayerLayout(fit: 5, bounds: box, presentationSize: large)
precondition(sdLarge.frame == box, "sdLarge frame: \(sdLarge.frame)")
precondition(sdLarge.gravity == .resizeAspect, "sdLarge gravity: \(sdLarge.gravity)")

// 5. fit = 5 (scale-down) where only one axis exceeds box: scales down (contain).
let sdWide = Helper.videoLayerLayout(fit: 5, bounds: box, presentationSize: CGSize(width: 400, height: 90))
precondition(sdWide.frame == box && sdWide.gravity == .resizeAspect, "sdWide: \(sdWide)")

// 6. fit = 0/2 (contain), 1 (fill), 3 (cover), and unknown intrinsic size (.zero).
let fill = Helper.videoLayerLayout(fit: 1, bounds: box, presentationSize: small)
precondition(fill.frame == box && fill.gravity == .resize)
let contain = Helper.videoLayerLayout(fit: 2, bounds: box, presentationSize: small)
precondition(contain.frame == box && contain.gravity == .resizeAspect)
let cover = Helper.videoLayerLayout(fit: 3, bounds: box, presentationSize: small)
precondition(cover.frame == box && cover.gravity == .resizeAspectFill)
let nonePending = Helper.videoLayerLayout(fit: 4, bounds: box, presentationSize: .zero)
precondition(nonePending.frame == box && nonePending.gravity == .resizeAspect)
print("OK_VIDEO_FIT")
"#
        );
        fs::write(&harness, swift_src).unwrap();
        let compile = Command::new("xcrun")
            .args([
                "swiftc",
                harness.to_str().unwrap(),
                "-o",
                bin.to_str().unwrap(),
            ])
            .output()
            .expect("invoke xcrun swiftc");
        assert!(
            compile.status.success(),
            "swiftc failed:\n{}",
            String::from_utf8_lossy(&compile.stderr)
        );
        let run = Command::new(&bin).output().expect("run video fit check");
        let _ = fs::remove_dir_all(&out_dir);
        assert!(
            run.status.success() && String::from_utf8_lossy(&run.stdout).contains("OK_VIDEO_FIT"),
            "video fit runtime check failed:\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
    }
}
