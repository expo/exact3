import { createContext, runInContext } from 'node:vm';
import { readFileSync } from 'node:fs';

for (const job of ['count','bell','tide','station','zod','effect','marked','j8','j7']) {
  for (const variant of ['source','bundle']) {
    const seen = [];
    const trap = name => (...args) => {
      seen.push([name, args.length]);
      throw Error('forbidden during build: ' + name);
    };
    const context = createContext({
      URL, TextEncoder, TextDecoder, AbortController,
      fetch:trap('fetch'), setTimeout:trap('timer'), clearTimeout:trap('timer'),
      silence:trap('silence'),
      console: new Proxy({}, {get:(_,name)=>trap('console.'+String(name))})
    });
    runInContext(`
      const RealDate=Date;
      globalThis.Date=class extends RealDate {
        constructor(...a){if(a.length===0)denyDate();super(...a)}
        static now(){denyDate()}
      };
      Math.random=denyRandom;
    `, Object.assign(context, {denyDate:trap('Date'),denyRandom:trap('Math.random')}));
    let error;
    try {runInContext(readFileSync(`input/${job}.${variant}.js`,'utf8'), context);}
    catch(e) {error=String(e);}
    process.stdout.write(JSON.stringify({job,variant,seen,error,clean:!seen.length && !error})+'\n');
  }
}
