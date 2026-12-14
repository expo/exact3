// The source table's emitted page against the hostless engine, with retained mutations.
import { beforeAll, afterAll, expect, test } from 'bun:test';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import {suiteBrowser} from '../../tools/browser/launch.mjs';
import {fixtureReady} from './support/browser.mjs';
const root=resolve(import.meta.dir,'../..');
let temp,data,browser,page,server,html,body,status;
beforeAll(async()=>{
  const target=resolve(root,'target');
  mkdirSync(target,{recursive:true});
  temp=mkdtempSync(resolve(target,'sources-browser-'));
  const cases=resolve(temp,'cases.json');
  const run=Bun.spawnSync(['cargo','test','-q','-p','exact-static-web','--test','sources','sources_table_matches_engine','--','--include-ignored'],{cwd:root,env:{...process.env,EXACT_SOURCES_CASES_OUT:cases},stdout:'inherit',stderr:'inherit'});
  if(run.exitCode)throw Error('source comparison failed');
  data=JSON.parse(readFileSync(cases,'utf8'));
  browser=await suiteBrowser();
  page=await browser.newPage();
  server=Bun.serve({hostname:'127.0.0.1',port:0,fetch:req=>new URL(req.url).pathname==='/rows'?new Response(body,{status}):new Response(html.replaceAll('https://sources.example',server.url.origin),{headers:{'content-type':'text/html'}})});
},180000);
afterAll(async()=>{
  try{server?.stop(true);await browser?.close()}
  finally{if(temp)rmSync(temp,{recursive:true,force:true})}
});
async function show(document=data.html,rows=data.rows,code=200){
  html=document;body=rows;status=code;
  await page.goto(server.url.href);
  await fixtureReady(page, 'sources', `document.querySelector('[data-testid="failure"]')?.textContent!=='none'||!!document.querySelector('[data-testid="bool-0"]')`);
  const seen=await page.locator('[data-testid]').evaluateAll(nodes=>Object.fromEntries(nodes.map(n=>[n.dataset.testid,n.textContent])));
  for(const key in seen)seen[key]=seen[key].replaceAll(server.url.origin,'https://sources.example');
  return seen;
}
const diff=(want,seen)=>Object.keys(want).filter(k=>want[k]!==seen[k]);
test('every source row agrees in Chrome',async()=>{
  const seen=await show();expect(diff(data.engine,seen)).toEqual([]);
  const refusal=await show(data.html,'{"private":"hidden"}',403);
  expect(diff(data.refusal,refusal)).toEqual([]);
  if(process.env.EXACT_SOURCES_RECORD==='1')writeFileSync(resolve(root,'web/tests/sources-chrome.json'),JSON.stringify({engine:data.engine,refusal:data.refusal,html:data.html,chrome:browser.browser.version()},null,1)+'\n');
});
test('seeded source decoders are refused',async()=>{
  const seeds=[
    ["$scalar(v,'boolean')","String(v)",data.rows,data.engine],
    ["v==null?null:","v==null?'null':",data.rows,data.engine],
    ["$scalar(v,'number')","v",'[{"number":"wrong"}]',{'failure':'load: field `number`: expected a number, got a string'}],
    ["source+': HTTP '+reply.status+' from '+origin","JSON.parse(reply.body).private",'{"private":"hidden"}',data.refusal,403],
  ];
  for(const [from,to,rows,want,code=200]of seeds){expect(data.html).toContain(from);const seen=await show(data.html.replaceAll(from,to),rows,code);expect(diff(want,seen).length,from).toBeGreaterThan(0)}
});

test('release and development fetches preserve the prior value on an invalid enum', async () => {
  const guard = 'if(!["open","closed"].includes(v))';
  async function read(document, answer, prior) {
    html = document;
    body = JSON.stringify(answer);
    status = 200;
    await page.goto(server.url.href);
    await fixtureReady(page, 'settled enum', `(() => {
      const failure = document.querySelector('[data-testid=failure]')?.textContent;
      const answer = document.querySelector('[data-testid=answer]')?.textContent;
      return failure !== undefined && (failure !== 'none' || answer !== ${JSON.stringify(prior)});
    })()`);
    return Object.fromEntries(await Promise.all(['answer', 'failure'].map(async id =>
      [id, await page.getByTestId(id).textContent()])));
  }
  expect(data.enums).toHaveLength(2);
  for (const row of data.enums) for (const mode of ['release', 'development']) {
    const document = row[mode], label = `${row.name} ${mode}`;
    expect(await read(document, row.good, row.refused.answer), label).toEqual(row.accepted);
    expect(await read(document, row.bad, row.refused.answer), label).toEqual(row.refused);
    expect(document.split(guard), label).toHaveLength(2);
    const seeded = await read(document.replace(guard, 'if(false)'), row.bad, row.refused.answer);
    expect(seeded, label).toEqual({answer: row.name === 'list' ? 'open|outside' : 'outside', failure: 'none'});
  }
});

test('a fetched list checks each enum once at both sizes', async () => {
  const guard = '["open","closed"].includes(v)';
  await page.addInitScript(() => {
    const includes = Array.prototype.includes;
    globalThis.enumWork = {checks: 0, words: 0, ms: 0};
    Array.prototype.includes = function (value, from) {
      if (this.length !== 2 || this[0] !== 'open' || this[1] !== 'closed') {
        return includes.call(this, value, from);
      }
      const start = performance.now();
      const accepted = includes.call(this, value, from);
      enumWork.checks++;
      enumWork.words += this.length;
      enumWork.ms += performance.now() - start;
      return accepted;
    };
  });
  const list = data.enums.find(row => row.name === 'list');
  for (const mode of ['release', 'development']) for (const rows of [8, 64]) {
    const within = work => work.checks === rows && work.words === 2 * rows;
    const text = Array(rows).fill('closed').join('|');
    body = JSON.stringify(Array(rows).fill({status: 'closed', verified: true}));
    status = 200;
    const work = async document => {
      html = document;
      await page.goto(server.url.href);
      await fixtureReady(page, 'accepted enum rows',
        `document.querySelector('[data-testid=answer]')?.textContent === ${JSON.stringify(text)}`);
      return page.evaluate(() => enumWork);
    };
    const accepted = await work(list[mode]);
    expect(within(accepted)).toBe(true);
    expect(list[mode].split(guard)).toHaveLength(2);
    const seeded = await work(list[mode].replace(guard, `(${guard}&&${guard})`));
    expect(seeded.checks).toBe(2 * rows);
    expect(within(seeded)).toBe(false);
    console.info('ENUM_WORK', JSON.stringify({mode, rows, accepted, seeded}));
  }
});

test('a failed internal turn is spent once, with a seed that retries it',async()=>{
  const hook="scan(true);schedule();";
  expect(data.html.split(hook)).toHaveLength(2);
  const broken=data.html.replace(hook,"globalThis.scans=(globalThis.scans||0)+1;if(globalThis.scans>1)throw Error('source scheduling failed');"+hook);
  const found=await show(broken);
  expect(found.failure).toBe('source scheduling failed');
  expect(await page.evaluate(()=>globalThis.scans)).toBe(2);
  const retry="failedTurn(entry,turn.error)";
  expect(broken).toContain(retry);
  html=broken.replace(retry,"turn(apply({failure:['error',turn.error.message,'']}))");body=data.rows;status=200;
  await page.goto(server.url.href);await page.waitForTimeout(100);
  expect(await page.evaluate(()=>globalThis.scans)).toBeGreaterThan(2);
});

for (const [mode, publication] of ['release', 'development'].entries()) {
  test(`feed recipe preserves rows across failure and retires the old account in ${publication}`, async () => {
    const reader = await browser.newPage();
    try {
      const replies = [
        {owner: 'default', posts: ['First post']},
        {owner: 'default', posts: [42]},
        {owner: 'default', posts: []},
        {owner: 'second', posts: ['Old account']},
        {owner: 'default', posts: ['Current account']},
      ];
      const accounts = [];
      let release;
      const held = new Promise(resolve => { release = resolve; });
      await reader.route('https://feed.example/accounts/*/feed', async route => {
        const index = accounts.length;
        accounts.push(new URL(route.request().url()).pathname.split('/')[2]);
        if (index === 3) await held;
        await route.fulfill({json: replies[index]});
      });
      html = data.recipes['fetch-loading-error'][mode];
      await reader.goto(server.url.href);
      const id = name => reader.getByTestId(name);
      await reader.getByText('First post', {exact:true}).waitFor();
      await id('refresh').click();
      await id('error').waitFor();
      expect(await id('post-0').textContent()).toBe('First post');
      await id('retry').click();
      await id('empty').waitFor();
      expect(await id('post-0').count()).toBe(0);
      const next = reader.waitForRequest('https://feed.example/accounts/second/feed');
      await id('switch').click();
      await next;
      await id('loading').waitFor();
      expect(await id('empty').count()).toBe(0);
      const retired = reader.waitForEvent('requestfailed', request => request.url().endsWith('/accounts/second/feed'));
      await id('switch').click();
      await reader.getByText('Current account', {exact:true}).waitFor();
      release();
      await retired;
      expect(await id('post-0').textContent()).toBe('Current account');
      expect(accounts).toEqual(['default', 'default', 'default', 'second', 'default']);
    } finally {
      await reader.close();
    }
  });

  test(`write recipe retains a refused draft and refreshes accepted tags in ${publication}`, async () => {
    const editor = await browser.newPage();
    try {
      const tags = [{name: 'Work'}];
      const submissions = [];
      const pending = Promise.withResolvers();
      await editor.route('https://tags.example/tags', async route => {
        if (route.request().method() === 'GET') return route.fulfill({json: tags});
        const {name} = route.request().postDataJSON();
        submissions.push(name);
        if (name === 'Offline') return route.abort('failed');
        const duplicate = tags.some(tag => tag.name.toLowerCase() === name.toLowerCase());
        if (!duplicate) {
          await pending.promise;
          tags.push({name});
        }
        return route.fulfill({json: {ok: !duplicate, error: duplicate ? 'Work is taken. Try another name.' : ''}});
      });
      html = data.recipes['after-a-write'][mode];
      await editor.goto(server.url.href);
      await editor.getByText('Work', {exact:true}).waitFor();
      const draft = editor.getByTestId('draft');
      const error = editor.getByTestId('add-error');
      await draft.fill('work');
      await draft.press('Enter');
      await editor.getByText('Work is taken. Try another name.', {exact:true}).waitFor();
      expect(await draft.inputValue()).toBe('work');
      await draft.fill('Offline');
      await editor.getByTestId('add').click();
      await editor.getByText("Couldn't save the tag. Try again.", {exact:true}).waitFor();
      expect(await draft.inputValue()).toBe('Offline');
      await draft.fill(' Home ');
      const saving = editor.waitForRequest(request => request.method() === 'POST');
      await editor.getByTestId('add').click();
      await saving;
      expect(await draft.isDisabled()).toBe(true);
      expect(await editor.getByTestId('add').isDisabled()).toBe(true);
      pending.resolve();
      await editor.getByText('Home', {exact:true}).waitFor();
      expect(await draft.inputValue()).toBe('');
      expect(await error.count()).toBe(0);
      expect(submissions).toEqual(['work','Offline','Home']);
    } finally {
      await editor.close();
    }
  });
}
