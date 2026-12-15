import BarcodeFormat from "@zxing/library/esm/core/BarcodeFormat.js";
import QRCodeWriter from "@zxing/library/esm/core/qrcode/QRCodeWriter.js";

class Label {
  constructor({ element, props }) {
    this.canvas = element.ownerDocument.createElement("canvas");
    this.canvas.width = this.canvas.height = 384;
    this.canvas.style.cssText = "display:block;width:100%;height:100%;image-rendering:pixelated";
    this.canvas.setAttribute("role", "img");
    element.append(this.canvas);
    this.setProps(props);
  }

  setProps({ code }) {
    if (!code || this.code === code) return;
    const size = this.canvas.width;
    const matrix = new QRCodeWriter().encode(code, BarcodeFormat.QR_CODE, size, size, null);
    const ctx = this.canvas.getContext("2d");
    const pixels = ctx.createImageData(size, size);
    for (let i = 0; i < size * size; i++) {
      const value = matrix.get(i % size, Math.floor(i / size)) ? 0 : 255;
      pixels.data.fill(value, 4 * i, 4 * i + 3);
      pixels.data[4 * i + 3] = 255;
    }
    ctx.putImageData(pixels, 0, 0);
    this.canvas.setAttribute("aria-label", "Product code " + code);
    this.code = code;
  }

  destroy() {
    this.canvas.remove();
  }
}

export const roster = { "item-label": { view: Label } };
