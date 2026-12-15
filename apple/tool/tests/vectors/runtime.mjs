import { execFileSync } from 'node:child_process';
import pin from '../../simulator-pin.json';

export const pixelDevices = [
  [2, 'com.apple.CoreSimulator.SimDeviceType.iPhone-SE-3rd-generation'],
  [3, pin.device_type],
];
export const deviceTypes = pixelDevices.map(([, type]) => type);

export function requireRuntime({ runtimes, devicetypes }) {
  const runtime = runtimes.find(r => r.identifier === pin.runtime && r.isAvailable);
  if (!runtime) throw Error(`simulator requires ${pin.runtime}; install it in Xcode Settings > Components`);
  for (const type of deviceTypes) {
    if (!devicetypes.some(d => d.identifier === type)
        || !(runtime.supportedDeviceTypes ?? []).some(d => d.identifier === type)) {
      throw Error(`simulator requires ${type} on ${pin.runtime}; install Xcode and the simulator components that support it`);
    }
  }
  return runtime;
}

export function platformRuntime() {
  // After an Xcode update even a read-only simctl query can open an authorization dialog.
  try {
    execFileSync('xcodebuild', ['-checkFirstLaunchStatus']);
  } catch (cause) {
    throw Error('Finish Xcode setup with xcodebuild -runFirstLaunch before checking the simulator runtime', { cause });
  }
  const list = execFileSync('xcrun', ['simctl', 'list', 'devicetypes', 'runtimes', '-j']);
  return requireRuntime(JSON.parse(list));
}

export function pixelRuntime() {
  const runtime = platformRuntime();
  console.log(`Simulator iOS ${runtime.version} (${runtime.buildversion}) on ${deviceTypes.join(', ')}`);
  return runtime.identifier;
}

if (import.meta.main) platformRuntime();
