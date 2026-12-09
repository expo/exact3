// StyleSheet, style normalization, and Animated primitives
// for Exact3's React Native compatibility layer.

import React, { useEffect, useRef, useState } from "react";
import { Appearance, Easing, windowDims } from "./rn-platform.js";

// ── StyleSheet & Rich RN-to-Exact3 Normalization ──────────────────────────────

function flattenInto(input, out) {
  if (!input || typeof input !== "object") return;
  if (Array.isArray(input)) {
    for (let i = 0; i < input.length; i++) {
      flattenInto(input[i], out);
    }
    return;
  }
  const keys = Object.keys(input);
  for (let i = 0; i < keys.length; i++) {
    const k = keys[i];
    const v = input[k];
    if (v !== undefined) {
      out[k] = v;
    }
  }
}

export const StyleSheet = {
  hairlineWidth: 0.5,
  absoluteFillObject: {
    position: "absolute",
    left: 0,
    right: 0,
    top: 0,
    bottom: 0,
  },
  absoluteFill: {
    position: "absolute",
    left: 0,
    right: 0,
    top: 0,
    bottom: 0,
  },
  create(styles) {
    return styles;
  },
  flatten(style) {
    if (!style) return undefined;
    if (!Array.isArray(style)) return style;
    const out = {};
    flattenInto(style, out);
    return out;
  },
  compose(a, b) {
    if (a != null && b != null) return [a, b];
    return a != null ? a : b;
  },
};

function parseFontWeight(w) {
  if (typeof w === "number") return w;
  if (w === "bold") return 700;
  if (w === "normal") return 400;
  const n = Number(w);
  return Number.isFinite(n) && n > 0 ? n : undefined;
}

function resolveAnimatedValue(v) {
  if (v && typeof v === "object" && typeof v.__getValue === "function") {
    return v.__getValue();
  }
  return v;
}

export function resolveColorValue(v) {
  if (typeof v === "string") return v;
  if (v && typeof v === "object") {
    if (typeof v.__getValue === "function") return String(v.__getValue());
    if (v.dynamic) return Appearance.getColorScheme() === "dark" ? v.dynamic.dark : v.dynamic.light;
  }
  return undefined;
}

function parseAngleDeg(v) {
  if (typeof v === "number") return v;
  if (typeof v === "string") {
    if (v.endsWith("deg")) return parseFloat(v) || 0;
    if (v.endsWith("rad")) return ((parseFloat(v) || 0) * 180) / Math.PI;
    return parseFloat(v) || 0;
  }
  return 0;
}

function applyTransformList(list, out) {
  if (!Array.isArray(list)) return;
  let tx = 0;
  let ty = 0;
  let sx = 1;
  let sy = 1;
  let rot = 0;
  let has = false;
  for (let i = 0; i < list.length; i++) {
    const item = list[i];
    if (!item || typeof item !== "object") continue;
    if (item.translateX !== undefined) {
      tx += Number(resolveAnimatedValue(item.translateX)) || 0;
      has = true;
    }
    if (item.translateY !== undefined) {
      ty += Number(resolveAnimatedValue(item.translateY)) || 0;
      has = true;
    }
    if (item.scale !== undefined) {
      const s = Number(resolveAnimatedValue(item.scale));
      if (Number.isFinite(s)) {
        sx *= s;
        sy *= s;
        has = true;
      }
    }
    if (item.scaleX !== undefined) {
      const s = Number(resolveAnimatedValue(item.scaleX));
      if (Number.isFinite(s)) {
        sx *= s;
        has = true;
      }
    }
    if (item.scaleY !== undefined) {
      const s = Number(resolveAnimatedValue(item.scaleY));
      if (Number.isFinite(s)) {
        sy *= s;
        has = true;
      }
    }
    if (item.rotate !== undefined || item.rotateZ !== undefined) {
      rot += parseAngleDeg(resolveAnimatedValue(item.rotate ?? item.rotateZ));
      has = true;
    }
  }
  if (has) {
    out.translateX = tx;
    out.translateY = ty;
    out.scaleX = sx;
    out.scaleY = sy;
    out.rotateDeg = rot;
  }
}

export function normalizeStyle(rawStyle, isFlexContainer) {
  const flat = StyleSheet.flatten(rawStyle);
  const out = isFlexContainer ? { display: "flex", flexDirection: "column" } : {};
  if (!flat) {
    return isFlexContainer ? out : undefined;
  }
  const keys = Object.keys(flat);
  for (let i = 0; i < keys.length; i++) {
    const k = keys[i];
    const v = resolveAnimatedValue(flat[k]);
    if (v === undefined || v === null) continue;
    switch (k) {
      case "paddingHorizontal":
      case "paddingInline":
        if (typeof v === "number") {
          out.paddingLeft = v;
          out.paddingRight = v;
        }
        break;
      case "paddingVertical":
      case "paddingBlock":
        if (typeof v === "number") {
          out.paddingTop = v;
          out.paddingBottom = v;
        }
        break;
      case "paddingStart":
        if (typeof v === "number") out.paddingLeft = v;
        break;
      case "paddingEnd":
        if (typeof v === "number") out.paddingRight = v;
        break;
      case "marginHorizontal":
      case "marginInline":
        if (typeof v === "number") {
          out.marginLeft = v;
          out.marginRight = v;
        }
        break;
      case "marginVertical":
      case "marginBlock":
        if (typeof v === "number") {
          out.marginTop = v;
          out.marginBottom = v;
        }
        break;
      case "marginStart":
        if (typeof v === "number") out.marginLeft = v;
        break;
      case "marginEnd":
        if (typeof v === "number") out.marginRight = v;
        break;
      case "flex":
        if (typeof v === "number" && v > 0) {
          out.flexGrow = v;
        }
        break;
      case "fontWeight": {
        const fw = parseFontWeight(v);
        if (fw !== undefined) out.fontWeight = fw;
        break;
      }
      case "borderTopWidth":
      case "borderRightWidth":
      case "borderBottomWidth":
      case "borderLeftWidth":
        if (typeof v === "number" && Number.isFinite(v) && v >= 0) {
          out[k] = v;
        }
        break;
      case "borderTopColor":
      case "borderRightColor":
      case "borderBottomColor":
      case "borderLeftColor":
      case "backgroundColor":
      case "borderColor":
      case "color":
      case "shadowColor": {
        const c = resolveColorValue(v);
        if (c !== undefined) out[k] = c;
        break;
      }
      case "shadowOffset":
        if (v && typeof v === "object") {
          if (typeof v.width === "number") out.shadowOffsetX = v.width;
          if (typeof v.height === "number") out.shadowOffsetY = v.height;
        }
        break;
      case "transform":
        applyTransformList(v, out);
        break;
      case "borderTopLeftRadius":
      case "borderTopRightRadius":
      case "borderBottomLeftRadius":
      case "borderBottomRightRadius":
        if (typeof v === "number" && out.borderRadius === undefined) {
          out.borderRadius = v;
        }
        break;
      case "width":
      case "height":
      case "minWidth":
      case "minHeight":
      case "maxWidth":
      case "maxHeight":
      case "top":
      case "right":
      case "bottom":
      case "left":
        if (typeof v === "number") {
          out[k] = v;
        } else if (typeof v === "string") {
          const vp = /^(-?\d+(?:\.\d+)?)(?:d|s|l)?v(h|w)$/i.exec(v.trim());
          if (vp) {
            const pct = Number(vp[1]) / 100;
            out[k] = pct * (vp[2].toLowerCase() === "h" ? windowDims.height : windowDims.width);
          } else {
            out[k] = v;
          }
        }
        break;
      case "zIndex":
        if (typeof v === "number" && Number.isFinite(v)) {
          out.zIndex = Math.round(v);
        }
        break;
      case "padding":
      case "paddingTop":
      case "paddingRight":
      case "paddingBottom":
      case "paddingLeft":
      case "margin":
      case "marginTop":
      case "marginRight":
      case "marginBottom":
      case "marginLeft":
      case "gap":
      case "rowGap":
      case "columnGap":
      case "borderWidth":
      case "borderRadius":
      case "fontSize":
      case "flexGrow":
      case "opacity":
      case "shadowOpacity":
      case "shadowRadius":
      case "elevation":
        if (typeof v === "number" && Number.isFinite(v)) {
          out[k] = v;
        }
        break;
      case "display":
        if (v === "contents") {
          out.display = "flex";
          if (out.flexGrow === undefined) out.flexGrow = 1;
        } else if (typeof v === "string") {
          out.display = v;
        }
        break;
      case "position":
      case "flexDirection":
      case "flexWrap":
      case "alignItems":
      case "alignSelf":
      case "justifyContent":
      case "textAlign":
      case "borderStyle":
      case "fontStyle":
      case "fontFamily":
      case "textDecorationLine":
        if (typeof v === "string") {
          out[k] = v;
        }
        break;
      default:
        break;
    }
  }
  return out;
}

// ── Animated (Real frame-by-frame timing & spring over rAF!) ──────────────────

export class AnimatedNode {
  __getValue() {
    return 0;
  }
  __subscribe(_fn) {
    return () => {};
  }
  interpolate(config) {
    return new AnimatedInterpolation(this, config);
  }
}

class AnimatedInterpolation extends AnimatedNode {
  constructor(parent, config) {
    super();
    this._parent = parent;
    this._inputRange = (config && config.inputRange) || [0, 1];
    this._outputRange = (config && config.outputRange) || [0, 1];
  }
  __getValue() {
    const x = this._parent.__getValue();
    const inp = this._inputRange;
    const out = this._outputRange;
    if (inp.length < 2 || out.length < 2) return out[0];
    if (x <= inp[0]) return out[0];
    if (x >= inp[inp.length - 1]) return out[out.length - 1];
    for (let i = 0; i < inp.length - 1; i++) {
      if (x >= inp[i] && x <= inp[i + 1]) {
        const t = (x - inp[i]) / (inp[i + 1] - inp[i] || 1);
        const a = out[i];
        const b = out[i + 1];
        if (typeof a === "number" && typeof b === "number") {
          return a + (b - a) * t;
        }
        if (typeof a === "string" && typeof b === "string" && a.endsWith("deg") && b.endsWith("deg")) {
          const da = parseFloat(a) || 0;
          const db = parseFloat(b) || 0;
          return `${da + (db - da) * t}deg`;
        }
        return t < 0.5 ? a : b;
      }
    }
    return out[out.length - 1];
  }
  __subscribe(fn) {
    return this._parent.__subscribe(fn);
  }
}

export class AnimatedValue extends AnimatedNode {
  constructor(initial) {
    super();
    this._value = Number(initial) || 0;
    this._offset = 0;
    this._listeners = new Set();
    this._activeRaf = null;
  }
  __getValue() {
    return this._value + this._offset;
  }
  setValue(next) {
    const v = Number(next) || 0;
    if (v === this._value) return;
    this._value = v;
    for (const fn of this._listeners) {
      try {
        fn({ value: this.__getValue() });
      } catch (_e) {}
    }
  }
  setOffset(offset) {
    this._offset = Number(offset) || 0;
  }
  flattenOffset() {
    this._value += this._offset;
    this._offset = 0;
  }
  extractOffset() {
    this._offset += this._value;
    this._value = 0;
  }
  stopAnimation(cb) {
    if (this._activeRaf != null) {
      cancelAnimationFrame(this._activeRaf);
      this._activeRaf = null;
    }
    if (typeof cb === "function") cb(this.__getValue());
  }
  resetAnimation(cb) {
    this.stopAnimation(cb);
  }
  __subscribe(fn) {
    this._listeners.add(fn);
    return () => this._listeners.delete(fn);
  }
  addListener(fn) {
    this._listeners.add(fn);
    return fn;
  }
  removeListener(id) {
    this._listeners.delete(id);
  }
  removeAllListeners() {
    this._listeners.clear();
  }
}

export class AnimatedValueXY {
  constructor(valueIn) {
    const v = valueIn || { x: 0, y: 0 };
    this.x = v.x instanceof AnimatedValue ? v.x : new AnimatedValue(v.x || 0);
    this.y = v.y instanceof AnimatedValue ? v.y : new AnimatedValue(v.y || 0);
  }
  setValue(v) {
    this.x.setValue(v.x);
    this.y.setValue(v.y);
  }
  setOffset(v) {
    this.x.setOffset(v.x);
    this.y.setOffset(v.y);
  }
  flattenOffset() {
    this.x.flattenOffset();
    this.y.flattenOffset();
  }
  extractOffset() {
    this.x.extractOffset();
    this.y.extractOffset();
  }
  stopAnimation(cb) {
    this.x.stopAnimation();
    this.y.stopAnimation();
    if (typeof cb === "function") cb({ x: this.x.__getValue(), y: this.y.__getValue() });
  }
  getLayout() {
    return { left: this.x, top: this.y };
  }
  getTranslateTransform() {
    return [{ translateX: this.x }, { translateY: this.y }];
  }
  addListener() {
    return "";
  }
  removeListener() {}
  removeAllListeners() {}
}

export function useAnimatedValue(initialValue) {
  const ref = useRef(null);
  if (ref.current === null) {
    ref.current = new AnimatedValue(initialValue);
  }
  return ref.current;
}

function collectAnimatedDeps(style, out) {
  if (!style || typeof style !== "object") return;
  if (Array.isArray(style)) {
    for (let i = 0; i < style.length; i++) collectAnimatedDeps(style[i], out);
    return;
  }
  const keys = Object.keys(style);
  for (let i = 0; i < keys.length; i++) {
    const v = style[keys[i]];
    if (v && typeof v === "object") {
      if (typeof v.__subscribe === "function") {
        out.push(v);
      } else if (keys[i] === "transform" && Array.isArray(v)) {
        for (let j = 0; j < v.length; j++) collectAnimatedDeps(v[j], out);
      }
    }
  }
}

export function createAnimatedComponent(Base) {
  return React.forwardRef(function AnimatedWrapper(props, ref) {
    const [, setTick] = useState(0);
    useEffect(() => {
      const deps = [];
      collectAnimatedDeps(props.style, deps);
      if (deps.length === 0) return;
      const unsubs = deps.map((d) => d.__subscribe(() => setTick((n) => n + 1)));
      return () => {
        for (let i = 0; i < unsubs.length; i++) unsubs[i]();
      };
    }, [props.style]);
    return React.createElement(Base, { ...props, ref });
  });
}


// ── Real frame-driven Animated.timing & Animated.spring ───────────────────────

export function runTimingAnimation(value, config) {
  let stopped = false;
  let rafId = null;
  const duration = Math.max(0, Number(config && config.duration !== undefined ? config.duration : 350));
  const easing = (config && typeof config.easing === "function" ? config.easing : Easing.ease);
  const toValue = Number(config && config.toValue !== undefined ? config.toValue : 1);

  return {
    start(cb) {
      stopped = false;
      if (!value || typeof value.setValue !== "function") {
        if (typeof cb === "function") cb({ finished: true });
        return;
      }
      if (duration <= 0) {
        value.setValue(toValue);
        if (typeof cb === "function") cb({ finished: true });
        return;
      }
      const fromValue = value.__getValue();
      const startTime = performance.now();
      const step = (now) => {
        if (stopped) {
          if (typeof cb === "function") cb({ finished: false });
          return;
        }
        const elapsed = Math.max(0, now - startTime);
        const progress = Math.min(1, elapsed / duration);
        const eased = easing(progress);
        value.setValue(fromValue + (toValue - fromValue) * eased);
        if (progress < 1) {
          rafId = requestAnimationFrame(step);
          value._activeRaf = rafId;
        } else {
          value._activeRaf = null;
          if (typeof cb === "function") cb({ finished: true });
        }
      };
      rafId = requestAnimationFrame(step);
      value._activeRaf = rafId;
    },
    stop() {
      stopped = true;
      if (rafId != null) {
        cancelAnimationFrame(rafId);
        rafId = null;
      }
    },
    reset() {
      this.stop();
    },
  };
}

export function runSpringAnimation(value, config) {
  let stopped = false;
  let rafId = null;
  const toValue = Number(config && config.toValue !== undefined ? config.toValue : 1);
  const stiffness = Number(config && config.stiffness) || 140;
  const damping = Number(config && config.damping) || 14;
  const mass = Number(config && config.mass) || 1;

  return {
    start(cb) {
      stopped = false;
      if (!value || typeof value.setValue !== "function") {
        if (typeof cb === "function") cb({ finished: true });
        return;
      }
      let pos = value.__getValue();
      let vel = Number(config && config.velocity) || 0;
      let lastTime = performance.now();
      let frames = 0;
      const step = (now) => {
        if (stopped) {
          if (typeof cb === "function") cb({ finished: false });
          return;
        }
        const dt = Math.min(0.032, Math.max(0.008, (now - lastTime) / 1000));
        lastTime = now;
        const force = -stiffness * (pos - toValue);
        const dampForce = -damping * vel;
        const acc = (force + dampForce) / mass;
        vel += acc * dt;
        pos += vel * dt;
        frames += 1;
        if ((Math.abs(vel) < 0.01 && Math.abs(pos - toValue) < 0.01) || frames > 120) {
          value.setValue(toValue);
          value._activeRaf = null;
          if (typeof cb === "function") cb({ finished: true });
          return;
        }
        value.setValue(pos);
        rafId = requestAnimationFrame(step);
        value._activeRaf = rafId;
      };
      rafId = requestAnimationFrame(step);
      value._activeRaf = rafId;
    },
    stop() {
      stopped = true;
      if (rafId != null) {
        cancelAnimationFrame(rafId);
        rafId = null;
      }
    },
    reset() {
      this.stop();
    },
  };
}

export function makeParallelAnim(anims) {
  return {
    start(cb) {
      if (!Array.isArray(anims) || anims.length === 0) {
        if (typeof cb === "function") cb({ finished: true });
        return;
      }
      let remaining = anims.length;
      for (let i = 0; i < anims.length; i++) {
        const a = anims[i];
        if (a && typeof a.start === "function") {
          a.start(() => {
            remaining -= 1;
            if (remaining === 0 && typeof cb === "function") cb({ finished: true });
          });
        } else {
          remaining -= 1;
        }
      }
    },
    stop() {
      if (Array.isArray(anims)) anims.forEach((a) => a && a.stop && a.stop());
    },
    reset() {
      this.stop();
    },
  };
}

export function makeSequenceAnim(anims) {
  let stopped = false;
  return {
    start(cb) {
      stopped = false;
      let idx = 0;
      const next = () => {
        if (stopped || !Array.isArray(anims) || idx >= anims.length) {
          if (typeof cb === "function") cb({ finished: !stopped });
          return;
        }
        const a = anims[idx++];
        if (a && typeof a.start === "function") a.start(next);
        else next();
      };
      next();
    },
    stop() {
      stopped = true;
      if (Array.isArray(anims)) anims.forEach((a) => a && a.stop && a.stop());
    },
    reset() {
      this.stop();
    },
  };
}

