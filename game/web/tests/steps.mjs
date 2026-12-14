import { Owner } from '../../scripts/check-owner.mjs';
import { connectedBrowser, runCommand } from '../../scripts/check-resources.mjs';
export { signingCopyOf } from '../../scripts/check-resources.mjs';
import { chromiumSandboxArgs } from '../../../tools/browser/launch.mjs';

export const limits = { launch: 15000, page: 15000, group: 60000, close: 15000, build: 120000, cleanup: 15000 };
export const deadlineSeeds = ['never-settles', 'page-never-settles', 'close-never-settles', 'launch-never-settles'];
const never = () => new Promise(() => {});
// One owner per run; a timeout prevents the abandoned operation starting another step.
export class Steps {
  constructor(seed = '', owner = new Owner()) { this.seed = seed; this.owner = owner; this.failure = null; this.pages = 0; }
  async step(name, waiting, milliseconds, run, cleanup = false) {
    if (!cleanup && (this.failure || this.owner.closing)) throw this.failure ?? Error('check cleanup has begun');
    const start = performance.now();
    console.error(JSON.stringify({ step: name, waiting, limitMs: milliseconds, state: 'start' }));
    let timer;
    try {
      return await Promise.race([Promise.resolve().then(run), new Promise((_, reject) => {
        timer = setTimeout(() => {
          const error = Error(`${name}: deadline ${milliseconds} ms waiting for ${waiting}; fix: inspect this step's browser or worker completion`);
          this.failure ??= error; reject(error);
        }, milliseconds);
      })]);
    } finally {
      clearTimeout(timer);
      console.error(JSON.stringify({ step: name, elapsedMs: Math.round(performance.now() - start), state: 'end' }));
    }
  }
  build(args, directory) {
    return this.step(args.join(' '), 'command to exit successfully', limits.build,
      () => runCommand(this.owner, args, { GAME_WEB_DIST: directory }));
  }
  group(name, run) {
    const seeded = this.seed === 'never-settles';
    return this.step(seeded ? this.seed : name, 'acceptance group to return', seeded ? 1000 : limits.group, seeded ? never : run);
  }
  async launch(executable, name, { software = false } = {}) {
    this.raw = await connectedBrowser(this.owner, executable, {
      name,
      // The sandbox's setting is the launcher's (`CHROME_NO_SANDBOX`), on a host where Chromium runs without one.
      args: ['--enable-unsafe-webgpu', '--enable-automation', '--disable-background-timer-throttling', '--disable-renderer-backgrounding', '--disable-backgrounding-occluded-windows', ...chromiumSandboxArgs(),
        // The canvas also needs a graphics backend. Disabling the GPU process can lose the device on presentation.
        ...(software ? ['--use-angle=swiftshader', '--use-webgpu-adapter=swiftshader'] : [])],
      ...(this.seed === 'launch-never-settles' ? { name: this.seed, connect: never, connectLimit: 1000 } : {}),
    });
    this.browser = this.raw.browser;
    this.child = this.raw.child;
    this.directory = this.raw.profile;
    this.signingCopy = this.raw.state.ownership;
    return {
      version: () => this.browser.version(),
      newPage: options => this.page(name, options),
      newProfilePage: options => this.page(name, options, this.browser.contexts()[0]),
    };
  }
  async page(group, options, context) {
    const name = `${group}.page-${++this.pages}`;
    const page = await this.raw.newPage(options, context);
    page.setDefaultTimeout(limits.page);
    page.setDefaultNavigationTimeout(limits.page);
    for (const method of ['goto', 'reload', 'evaluate', 'close']) {
      const run = page[method].bind(page);
      page[method] = (...args) => {
        const seeded = this.seed === 'page-never-settles' && method === 'goto';
        const waiting = method === 'goto' ? args[0] : method === 'evaluate' ? args[1]?.method ? `worker ${args[1].method} reply` : `page script ${String(args[0]).slice(0, 160)}` : `page ${method}`;
        return this.step(seeded ? this.seed : `${name}.${method}`, waiting, seeded ? 1000 : method === 'close' ? limits.close : limits.page,
          seeded ? never : () => run(...args), method === 'close');
      };
    }
    return page;
  }
  async close(name) {
    if (!this.raw) return;
    const raw = this.raw;
    if (this.seed === 'close-never-settles') {
      const process = raw.entries.find(entry => entry.name.endsWith('process and signing copy'));
      process.name = this.seed;
      process.release = never;
      process.limits.release = 1000;
    }
    await raw.close();
    this.raw = this.browser = this.child = this.directory = undefined;
    if (this.owner.error) throw this.owner.error;
  }
}
