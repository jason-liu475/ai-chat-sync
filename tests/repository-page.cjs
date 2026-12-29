// Optional end-to-end test. Playwright is a development dependency only.
// No provider API is contacted: authorized API responses are simulated in the page.
const { chromium } = require("playwright");
const { mkdtempSync, writeFileSync, readFileSync, mkdirSync } = require("node:fs");
const path = require("node:path");
const { spawn, execFileSync } = require("node:child_process");
const { once } = require("node:events");
const readline = require("node:readline");
const assert = require("node:assert/strict");

async function test() {
  const exe = path.resolve(process.argv[2]);
  const home = mkdtempSync(path.join(require("node:os").tmpdir(),"repo-ui-"));
  const root = path.join(home, "new database");
  const cfg = path.join(root, "config.json");
  const args = ["--root",root];
  const env = { ...process.env, GITHUB_TOKEN:"", GITEE_TOKEN:"", GITLAB_TOKEN:"" };
  const cli = (...params) => JSON.parse(execFileSync(exe,[...args,...params],{env,encoding:"utf8"}));
  const proc = spawn(exe,[...args,"ui","--no-open"],{stdio:["ignore","pipe","inherit"],env});
  const done = once(proc,'exit');
  const lines = readline.createInterface({input:proc.stdout});
  let browser;
  try {
    const [url]=await once(lines,"line");
    assert.match(url,/^http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\/$/);
    browser=await chromium.launch({headless:true,executablePath:process.env.TEST_CHROME || undefined});
    const context=await browser.newContext({viewport:{width:1300,height:862}});
    const page=await context.newPage();
    page.setDefaultTimeout(8000);
    const errors=[];
    page.on("pageerror",e=>errors.push(e.message));
    const snapshot=async state=>{
      if(process.env.UI_SNAPSHOTS) await page.screenshot({path:path.join(process.env.UI_SNAPSHOTS,state+".png"),fullPage:true});
    };
    const $=name=>page.locator("#"+name);
    const choose=async mode=>{
      await $("language").selectOption(mode);
      await page.waitForFunction(()=>!document.querySelector("#language").disabled);
      const saved=cli("language");
      assert.equal(saved.mode,mode);
      assert.equal(await $("language").inputValue(),mode);
      assert.equal(await page.locator("html").getAttribute("lang"),saved.effective==="zh"?"zh-CN":"en");
    };
    const fits=async()=>assert(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
    const requests=[];
    await context.route('**/*', async route=>{
      const u=route.request().url();
      if(!u.startsWith(url)){errors.push("unexpected external traffic"); return route.abort();}
      const verb=u.slice(url.length);
      if(verb==='api/set-recovery'||verb==='api/recovery-info'){errors.push("unexpected backup request"); return route.abort();}
      if(!['api/account','api/create','api/enable'].includes(verb))return route.continue();
      const body=route.request().postDataJSON();
      requests.push(verb);
      let data;
      if(verb==='api/account'){
        assert.equal(body.provider,'github');
        data={account:"demo-owner"};
      }else{
        const config=JSON.parse(readFileSync(cfg,'utf8'));
        if(verb==='api/create'){
          assert.deepEqual(body,{confirm:true,name:'ai-chat-history',provider:'github',account:'demo-owner'});
          config.pending_remote='https://github.com/demo-owner/ai-chat-history.git';
        }else{
          assert.deepEqual(body,{confirm:true,remote:config.pending_remote});
          config.remote=config.pending_remote;
          delete config.pending_remote;
        }
        writeFileSync(cfg,JSON.stringify(config));
        data=cli("repo","show");
      }
      return route.fulfill({json:{ok:true,data}});
    });
    await page.addInitScript(()=>Object.defineProperty(navigator,"clipboard",{value:{writeText:async v=>window.copied=v}}));
    await page.goto(url);
    await $("init").waitFor();
    assert.equal(await $("initialize").isDisabled(),true);
    const initial=cli("language");
    assert.equal(initial.mode,"auto");
    assert.equal(initial.effective,initial.system);
    assert.equal(await $("language").inputValue(),"auto");
    assert.equal(await page.locator("html").getAttribute("lang"),initial.system==="zh"?"zh-CN":"en");
    await $("allowAll").check();
    await choose("en");
    assert(await $("allowAll").isChecked());
    assert(await $("initialize").isEnabled());
    assert.equal(await $("initialize").innerText(),"Initialize local archive");
    await page.reload();
    await $("init").waitFor();
    assert.equal(await $("language").inputValue(),"en");
    assert.equal(await $("initialize").innerText(),"Initialize local archive");
    cli("language","zh");
    await page.reload();
    await $("init").waitFor();
    assert.equal(await $("language").inputValue(),"zh");
    assert.equal(await $("initialize").innerText(),"初始化本机资料库");
    await choose("en");
    assert.equal(cli("repo").state,"uninitialized");
    cli("init","--all-projects","--source","inbox");
    mkdirSync(path.join(root,"inbox/manual/demo"),{recursive:true});
    writeFileSync(path.join(root,"inbox/manual/demo/data.txt"),"fixture");
    cli("sync","--local-only");
    await $("reload").click();
    await $("setup").waitFor();
    assert.equal(await $("sessions").textContent(),"1");
    assert.equal(await $("sessionLabel").innerText(),"chat");
    assert.equal(await $("newTab").innerText(),"New private repository");
    await snapshot("new-en");
    await page.setViewportSize({width:320,height:740});
    await fits();
    await page.setViewportSize({width:1300,height:862});
    await choose("zh");
    await snapshot("new");
    await $("existingTab").click();
    await $("remote").fill("https://fake:forbidden@github.com/org/repo");
    await choose("en");
    assert.equal(await $("remote").inputValue(),"https://fake:forbidden@github.com/org/repo");
    assert.match(await $("remote").getAttribute("placeholder"),/username/);
    await $("connect").click();
    await $("error").waitFor();
    assert(!((await $("error").textContent()).includes("forbidden")));
    assert.doesNotMatch(await $("error").textContent(),/\p{Script=Han}/u);
    await $("newTab").click();
    await page.locator('[data-provider="github"]').click();
    await $("name").fill("temporary-project");
    await choose("zh");
    assert.equal(await $("name").inputValue(),"temporary-project");
    assert.equal(await $("manualText").innerText(),"去 GitHub 手动创建");
    await $("name").fill("ai-chat-history");
    await $("account").click();
    await $("review").waitFor();
    assert.equal(await $("previewUrl").textContent(),"https://github.com/demo-owner/ai-chat-history");
    await choose("en");
    assert.equal(await $("chosenHost").textContent(),"GitHub");
    assert.equal(await $("chosenAccount").textContent(),"demo-owner");
    assert.equal(await $("create").innerText(),"Create private repository");
    await choose("zh");
    await $("create").click();
    await $("saved").waitFor();
    assert.equal(await $("enable").isDisabled(),true);
    assert.equal(await $("savedHeading").textContent(),"私有仓库已创建");
    assert.equal(await $("web").textContent(),"https://github.com/demo-owner/ai-chat-history");
    await snapshot("saved");
    await page.reload();
    await $("stage").waitFor();
    assert.equal(cli("repo","show").state,"staged");
    await page.locator("[data-copy=clone]").click();
    assert.equal(await page.evaluate(()=>window.copied),"https://github.com/demo-owner/ai-chat-history.git");
    assert.equal(await $("openRepo").getAttribute("href"),await $("web").textContent());
    await $("toast").waitFor({state:"hidden"});
    await page.setViewportSize({width:375,height:812});
    await snapshot("mobile");
    assert(await page.evaluate(()=>document.body.scrollWidth<=innerWidth));
    await $("consent").check();
    await $("enable").click();
    await $("connected").waitFor();
    const configured = readFileSync(cfg,'utf8');
    await $("setRecovery").click();
    assert(await $("saveRecovery").isDisabled());
    await $("cancelPassword").click();
    await $("passwordEditor").waitFor({state:"hidden"});
    assert.equal(readFileSync(cfg,'utf8'),configured);
    assert.equal(cli("repo","show").recovery_enabled,false);
    writeFileSync(path.join(root,"inbox/manual/demo/after.txt"),"optional-passphrase-fixture");
    cli("sync","--local-only");
    assert(JSON.stringify(cli("search","optional-passphrase-fixture")).includes("demo"));
    await page.reload();
    await $("connected").waitFor();
    assert.equal(await $("sessions").textContent(),"2");
    assert(await $("setRecovery").isVisible());
    assert.equal(await $("clone").textContent(),"https://github.com/demo-owner/ai-chat-history.git");
    await choose("auto");
    assert.deepEqual(cli("language"),initial);
    assert.deepEqual(requests,["api/account","api/create","api/enable"]);
    assert.deepEqual(errors,[]);
    await $("close").click();
    assert.equal((await done)[0],0);
    console.log("Browser test passed: CLI and settings language persistence, loopback, invalid URL, mock creation, copy, activation, skip backup, sync, search, layout, exit");
  }finally{
    if(browser) await browser.close();
    if(proc.exitCode===null)proc.kill();
    lines.close();
  }
}
test().catch(err=>{console.error(err.message);process.exitCode=1;});
