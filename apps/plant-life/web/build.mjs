import { contractWebApp } from '../../../web/game/build.mjs';

export { atomicPublish, resolveExactCommand } from '../../../web/game/build.mjs';
const app = contractWebApp(import.meta.dir + '/..', { port: 8088 });
export const {
  parseBuildArgs, buildPlan, buildWebApp, verifyWorldDist, verifyCombinedDist,
  createHostMount, createLazyMount, renderWorldBoot,
} = app;

if (import.meta.main) app.main();
