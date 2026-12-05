const retry = new URL(import.meta.url).searchParams.get('r');
export const {projectViewport: selectView} = await import(retry ? `./viewport-slab.mjs?r=${retry}` : './viewport-slab.mjs');
