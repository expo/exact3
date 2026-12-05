// @exact/location real Web host adapter (LLP 1210.005 D2/D4, P12, P14).
// Uses Geolocation API (navigator.geolocation) with per-session geofence tracking and AbortSignal.

export const PACKAGE_ID = "@exact/location";
export const LINK_SYMBOLS = Object.freeze([
  "exact_pkg_location_foreground",
  "exact_pkg_location_geofencing",
]);

const EARTH_RADIUS_M = 6371000;

export class ExactModuleError extends Error {
  constructor(code, message) {
    super(message || code);
    this.name = "ExactModuleError";
    this.code = code;
  }
}

export function haversineMeters(lat1, lon1, lat2, lon2) {
  const toRad = (d) => (d * Math.PI) / 180;
  const dLat = toRad(lat2 - lat1);
  const dLon = toRad(lon2 - lon1);
  const a =
    Math.sin(dLat / 2) ** 2 +
    Math.cos(toRad(lat1)) * Math.cos(toRad(lat2)) * Math.sin(dLon / 2) ** 2;
  return 2 * EARTH_RADIUS_M * Math.asin(Math.sqrt(Math.min(1, Math.max(0, a))));
}

export function createLocationAdapter(options = {}) {
  const hostNavigator =
    options.navigator ?? (typeof navigator !== "undefined" ? navigator : null);
  let destroyed = false;
  const watchIds = new Set();
  const geofences = new Map();

  function checkReady(signal) {
    if (destroyed) {
      throw new ExactModuleError("Destroyed", "location adapter has been destroyed");
    }
    if (signal?.aborted) {
      throw new ExactModuleError("Cancelled", "location operation aborted");
    }
  }

  async function getCurrentPosition(args = {}, callOptions = {}) {
    checkReady(callOptions.signal);
    const geo = hostNavigator?.geolocation;
    if (!geo || typeof geo.getCurrentPosition !== "function") {
      throw new ExactModuleError("Unavailable", "navigator.geolocation is unavailable");
    }
    const highAccuracy = args?.accuracy === "high";
    const { signal } = callOptions;
    return await new Promise((resolve, reject) => {
      let settled = false;
      const onAbort = () => {
        if (!settled) {
          settled = true;
          reject(new ExactModuleError("Cancelled", "location request aborted"));
        }
      };
      if (signal && typeof signal.addEventListener === "function") {
        signal.addEventListener("abort", onAbort, { once: true });
      }
      geo.getCurrentPosition(
        (pos) => {
          if (settled || destroyed) {
            return;
          }
          settled = true;
          signal?.removeEventListener?.("abort", onAbort);
          resolve({
            latitude: pos.coords.latitude,
            longitude: pos.coords.longitude,
            timestampMs: Math.max(0, Math.round(pos.timestamp || Date.now())),
          });
        },
        (err) => {
          if (settled) {
            return;
          }
          settled = true;
          signal?.removeEventListener?.("abort", onAbort);
          const code = err && err.code === 1 ? "PermissionDenied" : "Unavailable";
          reject(new ExactModuleError(code, err?.message || "geolocation failed"));
        },
        { enableHighAccuracy: highAccuracy, timeout: 15000, maximumAge: 0 },
      );
    });
  }

  async function registerGeofence(args = {}, callOptions = {}) {
    checkReady(callOptions.signal);
    const id = String(args?.id || "").trim();
    if (!id || id.length > 128) {
      throw new ExactModuleError("InvalidRegionId", "geofence id must be 1..128 bytes");
    }
    const latitude = Number(args?.latitude ?? 0);
    const longitude = Number(args?.longitude ?? 0);
    const radiusM = Number(args?.radiusM ?? 100);
    if (
      !Number.isFinite(latitude) ||
      !Number.isFinite(longitude) ||
      latitude < -90 ||
      latitude > 90 ||
      longitude < -180 ||
      longitude > 180
    ) {
      throw new ExactModuleError("InvalidCoordinate", "coordinate out of WGS-84 bounds");
    }
    if (!Number.isFinite(radiusM) || radiusM < 10 || radiusM > 100000) {
      throw new ExactModuleError("InvalidRadius", "radiusM must be within 10..100000");
    }
    geofences.set(id, { id, latitude, longitude, radiusM, inside: false });
  }

  function destroy() {
    destroyed = true;
    const geo = hostNavigator?.geolocation;
    if (geo && typeof geo.clearWatch === "function") {
      for (const watchId of watchIds) {
        try {
          geo.clearWatch(watchId);
        } catch (_) {}
      }
    }
    watchIds.clear();
    geofences.clear();
  }

  return Object.freeze({
    packageId: PACKAGE_ID,
    linkSymbols: LINK_SYMBOLS,
    getCurrentPosition,
    registerGeofence,
    destroy,
  });
}

export async function getCurrentPosition(args = {}, options = {}) {
  const adapter = createLocationAdapter(options);
  try {
    return await adapter.getCurrentPosition(args, options);
  } finally {
    adapter.destroy();
  }
}

export async function registerGeofence(args = {}, options = {}) {
  const adapter = createLocationAdapter(options);
  try {
    return await adapter.registerGeofence(args, options);
  } finally {
    adapter.destroy();
  }
}
