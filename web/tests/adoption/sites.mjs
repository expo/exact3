import {createHash} from 'node:crypto';
import {mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {tmpdir} from 'node:os';
import {tool} from '../../../tools/browser/paths.mjs';
import {documentFor} from '../routes-publication.mjs';

const request = readFileSync(join(import.meta.dir, 'request.contract'), 'utf8');
const read = 'source read(id: number) -> number[]:\n  url "https://rows.example/list/{id}"\n\n';
const plain = request.slice(request.indexOf('component App:'), request.indexOf('  action follow')) +
  '  view:\n    column:\n' + request.slice(request.indexOf('      button press=revise'), request.indexOf('      if top(nav)'));
// Every reader only stores its argument and no press assigns the route, so each of these
// documents is admitted to ordered early input.
const routed = request.replaceAll(' render=request', '');
// The routed document with its third field read only by `change`. That field keeps it
// outside admission, where it is the reference publisher's page.
export const changeRead = routed.replace(' input=editDelayed change=editDelayed', ' change=editDelayed');
const deferred = request.replace('  tab start "/" render=request', '  tab start "/" render=build');
const retained = routed.replace('button press=revise testId','button press=revise retainFocus=true testId');
// Each press records the value it read, so the calls show where an edit fell among them.
const ordered = routed.replace('  state limit','  state calls = ""\n  state limit')
  .replace('    presses = presses + 1','    presses = presses + 1\n    calls = calls + `p${bound};`')
  .replace('      text delayed','      text calls testId="calls"\n      text delayed');
const viewport = routed.replace('component App:', 'type Window = { width: number }\ncomponent App:')
  .replace('  state limit', '  resource viewport = exactViewport() as shape Window\n  state limit')
  .replace('      text delayed', '      text `${viewport.width >= 5}` testId="width"\n      text delayed');
const resource = routed.replace('component App:', read + 'component App:')
  .replace('  state limit', '  resource rows = read(0) as shape number[] else empty()\n  state limit')
  .replace('      text delayed', '      text `${rows.length}` testId="rows"\n      text delayed');
export const kinds = {plain, routed, split: request, deferred, resource};

export function publications(shapes, referencePublisher) {
  const work = mkdtempSync(join(tmpdir(), 'web-adoption-'));
  const publisher = referencePublisher ?? tool(resolve(import.meta.dir, '../../..'), 'exact', ['-p', 'exact-cli', '--bin', 'exact']);
  const dirs = new Map();
  try {
    const members = readFileSync(join(import.meta.dir,'../fixtures/covered-request.contract'),'utf8');
    const group = members.replace('                if visit.name == "detail":', '                if copy == 0:');
    const feed = readFileSync(join(import.meta.dir,'../../../apps/web-fixture/feed/app.contract'),'utf8')
      .replaceAll('https://feed.example/{kind}','https://rows.example/list/{kind}');
    const unread = request.split('\n').filter(line => !line.startsWith('      input value=other') && !line.startsWith('      input value=delayed')).join('\n')
      .replace('input value=bound input=editBound','input value=bound readonly=false')
      .replace('              if visit.name == "home":', '              input value=bound input=editBound aria-label="Destination draft"\n              button press=editBound("written") testId="write":\n                text "Write"\n              if visit.name == "home":');
    const literalMode = `component App:
  action roomy:
    setMode("density", "roomy")
  view:
    column gap="space":
      button "Roomy" press=roomy testId="roomy"
`;
    const buttons = Object.fromEntries(Object.entries(kinds).map(([kind,source]) =>
      [kind+"-buttons",source.split("\n").filter(line=>!line.trimStart().startsWith("input ")).join("\n")]));
    const pressAndFocus = source => source.replace('button press=revise testId', 'button press=revise focus=reject testId');
    const listeners = {buttonListeners:pressAndFocus(buttons['routed-buttons']), mixedListeners:pressAndFocus(routed)};
    for (const [kind, source] of Object.entries(shapes ?? {...kinds, ...buttons, ...listeners, literalMode, feed, members, group, unread, viewport, ordered, retained})) {
      const app = join(work, kind);
      mkdirSync(app);
      writeFileSync(join(app, 'app.json'), '{"name":"Early controls","app":{"name":"Early controls","id":"dev.exact.early"}}');
      writeFileSync(join(app, 'app.contract'), source);
      if (kind === 'literalMode') writeFileSync(join(app, 'app.forma'),
        'forma pins\n\naxes\n  density = compact | roomy\n\ntheme\n  space = 4px\n    when density=roomy: 8px\n');
      for (const mode of ['release', 'development']) {
        const dir = join(app, mode), args = ['--static-web', 'build', app, '--out', dir];
        if (mode === 'development') args.push('--dev');
        if(shapes)args.push('--json');
        const built = Bun.spawnSync([publisher, ...args]);
        if (built.exitCode) throw Error(kind + '/' + mode + ': ' + built.stdout + built.stderr);
        if(shapes){
          const result=JSON.parse(built.stdout).result,needs=result.control_needs?.['index.html'];
          // A publisher built without the admitted writer heads its result with that; only
          // the reference publisher may be one, and it must be.
          if(!!result.admitted_control_writer!==!!referencePublisher)
            throw Error((referencePublisher?'The reference publisher admits documents':'This publisher was built without the admitted control writer')+': '+publisher);
          writeFileSync(join(dir,'early-control.json'),JSON.stringify(needs?.early_input??null));
        }
        dirs.set(kind + '/' + mode, dir);
      }
    }
  } catch (error) { rmSync(work, {recursive:true}); throw error; }
  return {dirs, close: () => rmSync(work, {recursive:true})};
}

export function regionScripts(dir, mutate) {
  // Each chunk body is edited once; the import map names the digest of the body sent.
  const bodies = new Map();
  const chunk = path => bodies.get(path) ?? bodies.set(path, mutate(readFileSync(join(dir, path), 'utf8'))).get(path);
  const seal = html => html.replace(/<script type="importmap">([^<]*)<\/script>/, (_, text) => {
    const map = JSON.parse(text);
    for (const path of Object.keys(map.integrity)) {
      map.integrity[path] = 'sha256-' + createHash('sha256').update(chunk(path)).digest('base64url');
    }
    return `<script type="importmap">${JSON.stringify(map)}</script>`;
  });
  return {seal, chunk};
}

// Hold the actual bytes on the wire. The original inline script still executes in its document.
export function site(dir, moment, mutate = s => s, policy = false) {
  const {seal,chunk} = regionScripts(dir, mutate);
  const eof = Promise.withResolvers(), requested = Promise.withResolvers(), reply = Promise.withResolvers(), returned = Promise.withResolvers();
  const image = Promise.withResolvers(), imageRequested = Promise.withResolvers();
  let activation;
  let scripts = 0, chunks = 0, resources = 0, delayTemplate = false;
  const server = Bun.serve({hostname:'127.0.0.1', port:0, async fetch(req) {
    const path = new URL(req.url).pathname;
    if (path === '/returned') { returned.resolve(await req.json()); return new Response(null,{status:204}); }
    if (path === '/activation.js')return new Response(activation,{headers:{'content-type':'text/javascript'}});
    if (path === '/eager.png') {
      if(scripts===2){imageRequested.resolve();await image.promise;}
      return new Response(null,{status:204,headers:{'cache-control':'no-store'}});
    }
    if (path === '/outside') return new Response('Outside', {headers:{'content-type':'text/html'}});
    if (path.startsWith('/list/')) {
      resources++;
      if (moment === 'reply') { requested.resolve(); await reply.promise; }
      return Response.json([1,2]);
    }
    if (path.startsWith('/regions/')) {
      const source = await Bun.file(join(dir, path)).text();
      chunks++;
      // The continuation can declare its route manifest before its export.
      if (delayTemplate || (moment === 'chunk' && source.includes('export default function({r,regionState,'))) {
        requested.resolve(); await reply.promise;
      }
      return new Response(chunk(path), {headers:{'content-type':'text/javascript'}});
    }
    if (!['/', '/home', '/away', '/detail'].includes(path)) return new Response(null, {status:404});
    const file = path === '/' ? 'index.html' :
      documentFor(await Bun.file(join(dir,'routes.json')).json(), path).document;
    let html = seal(mutate((await Bun.file(join(dir,file)).text()).replaceAll('https://rows.example', server.url.origin)));
    let at = html.lastIndexOf('<script>');
    if(moment==='back-image'){
      const tag='<img src="/eager.png" alt="">';
      html=html.slice(0,at)+tag+html.slice(at);
      at+=tag.length;
    }
    if (at < 0) throw Error('No activation script on ' + path);
    scripts++;
    const headers = {'content-type':'text/html'};
    if (moment?.startsWith('back')) headers['cache-control'] = 'no-store';
    if (policy) headers['content-security-policy'] = "script-src-attr 'none'";
    if (!(moment === 'script' && scripts === 1 || moment?.startsWith('back') && scripts === 2)) return new Response(html, {headers});
    if(moment==='back-loaded'){
      // Complete parsing and native restoration before the test attaches the saved script.
      const end=html.indexOf('</script>',at);
      activation=html.slice(at+'<script>'.length,end);
      requested.resolve();
      return new Response(html.slice(0,at)+'<script type="text/plain" id="activation"></script>'+html.slice(end+'</script>'.length),{headers});
    }
    return new Response(new ReadableStream({async start(body) {
      const bytes = new TextEncoder();
      body.enqueue(bytes.encode(html.slice(0, at)));
      requested.resolve();
      await reply.promise;
      if(moment==='back-stream'||moment==='back-image'){
        const end=html.lastIndexOf('</script>');
        body.enqueue(bytes.encode(html.slice(at,end)+'\n;window.scriptArrived=true;window.onScriptArrival?.();</script>'));
        await eof.promise;
        body.enqueue(bytes.encode(html.slice(end+'</script>'.length)));
      }else body.enqueue(bytes.encode(html.slice(at)));
      body.close();
    }}), {headers});
  }});
  return {imageRequested:imageRequested.promise, releaseImage:image.resolve, url: server.url.href, requested:requested.promise, returned:returned.promise, release:reply.resolve, finish:eof.resolve, holdTemplate() { delayTemplate = true; },
    counts: () => ({scripts, chunks, resources}), close() { image.resolve(); eof.resolve(); reply.resolve(); server.stop(true); }};
}

export function activateLoaded(page) {
  return page.evaluate(()=>new Promise((done,fail)=>{
    const script=document.createElement('script');
    script.src='/activation.js';script.onload=done;script.onerror=fail;
    const placeholder=document.getElementById('activation');
    // In the original stream the parser reaches this map only after adoption counts the rows.
    const map=placeholder.nextElementSibling;
    if(map?.matches('script[type="importmap"]'))document.head.append(map);
    placeholder.replaceWith(script);
  }));
}
