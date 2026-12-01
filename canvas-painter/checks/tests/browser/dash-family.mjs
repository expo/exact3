// One page per path, transform and width. Its rows differ only in stroke style.
const paths = {
  line: "ctx.moveTo(-21,0);ctx.lineTo(21,3);",
  acute: "ctx.moveTo(-16,15);ctx.lineTo(0,-16);ctx.lineTo(-5,17);",
  obtuse: "ctx.moveTo(-18,10);ctx.lineTo(0,-4);ctx.lineTo(18,0);",
  polygon: "ctx.moveTo(-14,-10);ctx.lineTo(16,-5);ctx.lineTo(8,15);ctx.closePath();",
  rect: "ctx.rect(-15,-12,30,24);",
  strokeRect: "ctx.strokeRect(-15,-12,30,24);",
  arc: "ctx.arc(0,0,17,-0.6,4.2);",
  circle: "ctx.arc(0,0,16,0,2*Math.PI);ctx.closePath();",
  ellipse: "ctx.ellipse(0,0,18,10,0.3,-0.5,5.4);",
  quadratic: "ctx.moveTo(-17,11);ctx.quadraticCurveTo(-3,-27,18,9);",
  cubic: "ctx.moveTo(-17,9);ctx.bezierCurveTo(-12,-26,9,23,17,-12);",
  subpaths: "ctx.moveTo(-18,-9);ctx.lineTo(9,-9);ctx.moveTo(-18,8);ctx.lineTo(13,8);ctx.lineTo(16,-2);",
};
const transforms = {
  identity: "", uniform: "ctx.scale(1.25,1.25);", nonuniform: "ctx.scale(1.3,0.7);",
  rotation: "ctx.rotate(0.35);", skew: "ctx.transform(1,0.25,-0.2,1,0,0);",
};
const widths = [0.25, 1, 3, 10];
const patterns = {
  one: [3], two: [7, 2], three: [5, 2, 1], four: [9, 3, 0, 3],
  dot: [0, 6], continuous: [4, 0], long: [128, 3], subpixel: [0.25, 0.5],
};
const controls = {
  "negative-entry": "ctx.setLineDash([6,3]);ctx.setLineDash([4,-1]);ctx.strokeRect(8,9,47,37);",
  "nonfinite-entry": "ctx.setLineDash([6,3]);ctx.setLineDash([4,NaN]);ctx.strokeRect(8,9,47,37);",
  "infinite-entry": "ctx.setLineDash([6,3]);ctx.setLineDash([Infinity,4]);ctx.strokeRect(8,9,47,37);",
  "all-zero": "ctx.setLineDash([0,0,0]);ctx.strokeRect(8,9,47,37);",
  "exact-join": "ctx.setLineDash([10,4]);ctx.moveTo(6,20);ctx.lineTo(16,20);ctx.lineTo(16,40);ctx.stroke();",
  "after-close": "ctx.setLineDash([6,3]);ctx.moveTo(10,10);ctx.lineTo(33,10);ctx.lineTo(33,25);ctx.closePath();ctx.lineTo(28,38);ctx.stroke();",
  "paint-transform": "ctx.setLineDash([6,3]);ctx.moveTo(8,25);ctx.lineTo(54,34);ctx.transform(1.5,0.3,0.2,0.7,4,0);ctx.stroke();",
  "rect-negative": "ctx.setLineDash([6,3]);ctx.rect(52,12,-39,31);ctx.stroke();",
  "stroke-rect-negative": "ctx.setLineDash([6,3]);ctx.strokeRect(52,12,-39,31);",
  "flat-stroke-rect": "ctx.lineWidth=6;ctx.setLineDash([7,4]);ctx.strokeRect(10,20,40,0);",
  "tall-stroke-rect": "ctx.lineWidth=6;ctx.setLineDash([7,4]);ctx.strokeRect(20,10,0,40);",
  "scaled-subpixel": "ctx.lineWidth=4;ctx.scale(1/16,1);ctx.setLineDash([1,1]);ctx.moveTo(0,16);ctx.lineTo(1024,16);ctx.stroke();",
  "arc-quadrant": "ctx.setLineDash([6,3]);ctx.arc(32,32,20,0,Math.PI/2);ctx.stroke();",
  "cubic-quadrant": "ctx.setLineDash([6,3]);ctx.moveTo(52,32);ctx.bezierCurveTo(52,43.045694996615865,43.045694996615865,52,32,52);ctx.stroke();",
};

export const dashPages = 1 + Object.keys(paths).length * Object.keys(transforms).length * widths.length;

export function dashPage(page) {
  if (!Number.isInteger(page) || page < 0 || page >= dashPages) throw Error("invalid dash page");
  if (page === 0) return Object.entries(controls).map(([name, body]) => ({ name: "dash-control/" + name, body }));
  const i = page - 1;
  const [kind, path] = Object.entries(paths)[Math.floor(i / (widths.length * Object.keys(transforms).length))];
  const [matrix, transform] = Object.entries(transforms)[Math.floor(i / widths.length) % Object.keys(transforms).length];
  const width = widths[i % widths.length];
  const rows = [];
  for (const [pattern, lengths] of Object.entries(patterns)) {
    for (const offset of [0, -2.5, 1.25, 1024.5]) {
      for (const cap of ["butt", "round", "square"]) {
        for (const join of ["miter", "round", "bevel"]) {
          rows.push({
            name: ["dash-family", kind, matrix, width, pattern, offset, cap, join].join("/"),
            body: 'ctx.translate(32,32);' + transform + 'ctx.lineWidth=' + width
              + ';ctx.setLineDash(' + JSON.stringify(lengths) + ');ctx.lineDashOffset=' + offset
              + ';ctx.lineCap="' + cap + '";ctx.lineJoin="' + join + '";ctx.beginPath();'
              + path + (kind === "strokeRect" ? "" : "ctx.stroke();"),
          });
        }
      }
    }
  }
  return rows;
}
