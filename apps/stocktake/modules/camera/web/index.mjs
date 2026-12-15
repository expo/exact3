import { BrowserMultiFormatReader } from "@zxing/library/esm/browser/BrowserMultiFormatReader.js";

const constraints = { video: { facingMode: { ideal: "environment" } }, audio: false };

export async function requestCamera() {
  try {
    const stream = await navigator.mediaDevices.getUserMedia(constraints);
    for (const track of stream.getTracks()) track.stop();
    return true;
  } catch {
    return false;
  }
}

class Scanner {
  constructor({ element, events }) {
    this.video = element.ownerDocument.createElement("video");
    this.video.muted = true;
    this.video.playsInline = true;
    this.video.style.cssText = "width:100%;height:100%;object-fit:cover;display:block";
    this.video.setAttribute("aria-label", "Product scanner");
    element.append(this.video);
    this.reader = new BrowserMultiFormatReader();
    this.start(events);
  }

  async start(events) {
    try {
      const stream = await navigator.mediaDevices.getUserMedia(constraints);
      if (this.stopped) {
        for (const track of stream.getTracks()) track.stop();
        return;
      }
      this.stream = stream;
      await this.reader.decodeFromStream(stream, this.video, result => {
        if (!result || this.stopped) return;
        this.stop();
        events.emit("scanned", result.getText());
      });
    } catch {
      if (this.stopped) return;
      this.stop();
      events.emit("unavailable", "Camera unavailable");
    }
  }

  stop() {
    if (this.stopped) return;
    this.stopped = true;
    this.reader.reset();
    for (const track of this.stream?.getTracks() ?? []) track.stop();
  }

  setProps() {}

  destroy() {
    this.stop();
    this.video.remove();
  }
}

export const roster = { "camera-box": { view: Scanner } };
