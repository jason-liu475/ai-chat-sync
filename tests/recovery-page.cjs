// Optional Playwright test. All requests (including the HTML) are intercepted.
// No CLI, local history, platform credentials, or provider connection is used.
const assert = require("node:assert/strict");
const {readFileSync, mkdirSync} = require("node:fs");
const path = require("node:path");
const {chromium} = require("playwright");

async function test() {
  const html = readFileSync(path.join(__dirname, "../src/repository.html"), "utf8");
  const url = "http://127.0.0.1:12497/mock-ui/";
  const web_url = "https://gitee.com/example-user/ai-chat-history";
  const remote = web_url + ".git";
  const repository = {provider:"gitee", slug:"example-user/ai-chat-history", web_url, remote};
  const secret = "测试专用🔑".repeat(3); // 15 Unicode scalars
  const state = (name, sessions = 0) => name === "uninitialized"
    ? {state:name,repository:null}
    : {state:name,repository:name==="local"?null:repository, sessions,
       pending:0, all_projects:true, project_count:1, excluded_count:0, interval:300};
  let current = state("configured", 26), enabled = false;
  const actions = [], errors = [];
  function reply(action, body) {
    actions.push(action);
    if(action==="status") return current;
    if(action==="account"){
      assert.deepEqual(body,{provider:"gitee"});
      return {account:"example-user"};
    }
    if(action==="recovery-info"){
      assert.deepEqual(body,{remote});
      return {enabled};
    }
    if(action==="enable"){
      assert.deepEqual(body,{remote,confirm:true});
      return current = {...state("configured",26), recovery_enabled:true};
    }
    assert.equal(body.remote,remote);
    assert.equal(body.confirm,true);
    if(action==="set-recovery"){
      assert.deepEqual(Object.keys(body).sort(),["confirm","password","remote"]);
      assert(body.password===secret);
      assert(!enabled);
      enabled = true;
      return {...current,recovery_enabled:true};
    }
    assert.equal(action,"restore");
    assert.deepEqual(Object.keys(body).sort(),["confirm","merge","password","remote"]);
    assert.equal(typeof body.merge,"boolean");
    if(body.password!==secret) return null;
    const sent=body.merge?2:0;
    current = state(body.merge?"configured":"staged",26+sent);
    return {...current,recovery_enabled:true,transfer:{received:26,sent,merged:body.merge}};
  }
  const browser = await chromium.launch({headless:true, executablePath:process.env.TEST_CHROME||undefined});
  try {
    const context = await browser.newContext({viewport:{width:1300,height:900},serviceWorkers:"block"});
    const page = await context.newPage();
    page.setDefaultTimeout(6000);
    const $ = id => page.locator("#"+id);
    const capture = async name => {
      if(!process.env.UI_SNAPSHOTS) return;
      mkdirSync(process.env.UI_SNAPSHOTS,{recursive:true});
      await page.screenshot({path:path.join(process.env.UI_SNAPSHOTS,name+".png"),fullPage:true});
    };
    const noLeak = async()=>{
      assert.equal(page.url(),url);
      assert(!((await page.content()).includes(secret)));
      assert(await page.evaluate(()=>!localStorage.length&&!sessionStorage.length));
      for(const id of ["newPassword","repeatPassword","restorePassword"])assert((await $(id).inputValue())==="");
    };
    const fits = async()=>assert(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
    page.on("pageerror",()=>errors.push("unexpected page error"));
    page.on("console",msg=>{if(msg.text().includes(secret))errors.push("password in console");});
    await context.route("**/*",async route=>{
      const req=route.request();
      if(req.url()===url&&req.method()==="GET")
        return route.fulfill({contentType:"text/html; charset=utf-8",body:html});
      if(!req.url().startsWith(url+"api/")||req.method()!=="POST"){
        errors.push("unexpected request");
        return route.abort();
      }
      const action=req.url().slice((url+"api/").length);
      try {
        const data=reply(action,req.postDataJSON());
        return route.fulfill({json:data?{ok:true,data}:{ok:false,error:"恢复密码不正确，请重新输入。"}});
      } catch {
        errors.push("unexpected request payload");
        return route.abort();
      }
    });
    await page.goto(url);
    await $("recoveryPanel").waitFor();
    assert.match(await $("recoveryPanel").innerText(),/可选/);
    assert.deepEqual(actions,["status"]);
    await $("checkRecovery").click();
    await $("noRecovery").waitFor();
    for(const field of [null,"newPassword","repeatPassword"]){
      if(field==="repeatPassword") await page.setViewportSize({width:360,height:740});
      await $("setRecovery").click();
      await $("passwordEditor").waitFor();
      await fits();
      assert(await $("toast").isHidden());
      if(field) await $(field).fill(secret);
      assert(await $("saveRecovery").isDisabled());
      assert.equal((await $("cancelPassword").innerText()).trim(),"暂不设置，继续使用");
      await $("cancelPassword").click();
      await $("passwordEditor").waitFor({state:"hidden"});
      assert.match(await $("toast").innerText(),/已跳过/);
      assert(await $("connected").isVisible());
      assert(await $("setRecovery").isVisible());
      await noLeak();
      assert.deepEqual(actions,["status","recovery-info"]);
    }
    await page.setViewportSize({width:1300,height:900});
    await $("setRecovery").click();
    await capture("set-password");
    for(const bad of ["a".repeat(18),"a".repeat(14),"🔐".repeat(14),"前".repeat(86)+"x"," "+secret,secret+" "]){
      await $("newPassword").fill(bad);
      await $("repeatPassword").fill(bad);
      assert(await $("saveRecovery").isDisabled());
    }
    await $("newPassword").fill(secret);
    await $("repeatPassword").fill(secret+"x");
    assert(await $("saveRecovery").isDisabled());
    await $("repeatPassword").fill(secret);
    await $("saveRecovery").click();
    await $("recoveryReady").waitFor();
    await noLeak();
    await capture("password-ready");
    assert(await $("setRecovery").isHidden());
    await page.reload();
    await $("checkRecovery").click();
    await $("recoveryReady").waitFor();
    assert.deepEqual(actions,["status","recovery-info","set-recovery","status","recovery-info"]);
    current=state("uninitialized");
    await page.reload();
    await $("startRestore").waitFor();
    await capture("new-device");
    await $("startRestore").click();
    await $("detectGitee").click();
    await page.waitForFunction(value=>document.getElementById("restoreRemote").value===value,remote);
    assert(!(await $("mergeLocal").isChecked()));
    const requestsBeforeEmpty=actions.length;
    await $("restoreNow").click();
    assert.match(await $("error").innerText(),/请输入恢复密码/);
    assert.equal(actions.length,requestsBeforeEmpty);
    await $("restorePassword").fill(secret);
    await $("cancelRestore").click();
    await noLeak();
    await $("startRestore").click();
    await $("restoreRemote").fill(remote);
    await capture("restore-password");
    await $("restorePassword").fill(secret+"incorrect");
    await $("restoreNow").click();
    await $("error").waitFor();
    assert.equal(current.state,"uninitialized");
    await noLeak();
    await $("restorePassword").fill(secret);
    await $("restoreNow").click();
    await $("restoreResult").waitFor();
    await $("stage").waitFor();
    assert.match(await $("restoreCounts").textContent(),/上传 0 条/);
    await noLeak();
    await $("consent").check();
    await $("enable").click();
    await $("connected").waitFor();
    current=state("staged");
    await page.reload();
    await $("startRestore").click();
    assert.equal(await $("restoreRemote").inputValue(),remote);
    assert(!(await $("restoreRemote").isEditable()));
    await $("cancelRestore").click();
    current=state("local",2);
    await page.setViewportSize({width:375,height:812});
    await page.reload();
    await $("startRestore").waitFor();
    await fits();
    await $("startRestore").click();
    await $("restoreRemote").fill(remote);
    await $("mergeLocal").check();
    await fits();
    await capture("restore-mobile");
    await $("restorePassword").fill(secret);
    await $("restoreNow").click();
    await $("restoreResult").waitFor();
    await $("connected").waitFor();
    assert.match(await $("restoreCounts").textContent(),/下载 26 条.*上传 2 条.*28 条/);
    await fits();
    await noLeak();
    await page.setViewportSize({width:1300,height:900});
    await capture("merged");
    assert.equal(actions.filter(a=>a==="restore").length,3);
    assert.deepEqual(errors,[]);
    console.log("Recovery page passed: optional password setup, validation, backup, Gitee default, restore, retry, staged enable, merge, responsive layout");
  } finally {
    await browser.close();
  }
}
test().catch(error=>{console.error(error.message);process.exitCode=1;});
