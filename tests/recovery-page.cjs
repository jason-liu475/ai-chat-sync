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
  let locale = {mode:"auto",effective:"zh",system:"zh"}, rejectLanguage = false;
  const actions = [], errors = [];
  function reply(action, body) {
    actions.push(action);
    if(action==="status") return {...current,language:locale};
    if(action==="language"){
      assert.deepEqual(Object.keys(body),["mode"]);
      assert(["auto","zh","en"].includes(body.mode));
      if(rejectLanguage)return null;
      return locale={...locale,mode:body.mode,effective:body.mode==="auto"?locale.system:body.mode};
    }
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
    const choose = async mode=>{
      await $("language").selectOption(mode);
      await page.waitForFunction(()=>!document.querySelector("#language").disabled);
      assert.equal(await $("language").inputValue(),locale.mode);
      assert.equal(await page.locator("html").getAttribute("lang"),locale.effective==="zh"?"zh-CN":"en");
    };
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
        const error = action==="language"?"Unable to save language.":"恢复密码不正确，请重新输入。";
        return route.fulfill({json:data?{ok:true,data}:{ok:false,error}});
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
    const start=actions.length;
    await choose("en");
    assert.match(await $("saveRecovery").innerText(),/Encrypt and save/);
    assert.match(await $("repeatAdvice").innerText(),/Passwords match/);
    assert.equal(await $("cancelPassword").innerText(),"Skip and continue");
    assert.equal(await $("language").getAttribute("aria-label"),"Language");
    assert.match(await $("newPassword").getAttribute("placeholder"),/Optional/);
    assert.equal(await $("reload").getAttribute("title"),"Refresh status");
    assert.equal(await page.title(),"Chat repository · AI Chat Sync");
    assert(await $("newPassword").inputValue()===secret);
    assert(await $("repeatPassword").inputValue()===secret);
    assert(!(await page.content()).includes(secret));
    assert(await $("saveRecovery").isEnabled());
    rejectLanguage=true;
    await choose("zh");
    assert.equal(await $("error").innerText(),"Unable to save language.");
    assert.equal(await $("language").inputValue(),"en");
    assert(await $("saveRecovery").isEnabled());
    rejectLanguage=false;
    await choose("auto");
    assert.equal(await $("repeatAdvice").innerText(),"两次输入一致。");
    assert.deepEqual(actions.slice(start),["language","language","language"]);
    await $("saveRecovery").click();
    await $("recoveryReady").waitFor();
    await noLeak();
    await capture("password-ready");
    assert(await $("setRecovery").isHidden());
    await page.reload();
    await $("checkRecovery").click();
    await $("recoveryReady").waitFor();
    assert.deepEqual(actions.filter(a=>a!=="language"),["status","recovery-info","set-recovery","status","recovery-info"]);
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
    await choose("en");
    assert(await $("restorePassword").inputValue()===secret);
    assert.equal(await $("restoreRemote").inputValue(),remote);
    assert.match(await $("addressHint").innerText(),/example-user/);
    await $("cancelRestore").click();
    assert.equal(await $("language").inputValue(),"en");
    assert.equal(await $("startRestore").innerText(),"Restore from repository");
    await choose("auto");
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
    await choose("en");
    assert(await $("consent").isChecked());
    assert(await $("enable").isEnabled());
    assert.match(await $("restoreCounts").innerText(),/26 downloaded.*0 uploaded/);
    await choose("zh");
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
    await page.setViewportSize({width:320,height:740});
    await choose("en");
    assert(await $("mergeLocal").isChecked());
    assert.equal(await $("restoreNow").innerText(),"Restore and merge");
    assert.equal(await $("restoreRemote").inputValue(),remote);
    await fits();
    await capture("restore-mobile-en");
    await choose("auto");
    await $("restorePassword").fill(secret);
    await $("restoreNow").click();
    await $("restoreResult").waitFor();
    await $("connected").waitFor();
    assert.match(await $("restoreCounts").textContent(),/下载 26 条.*上传 2 条.*28 条/);
    await fits();
    await noLeak();
    await page.setViewportSize({width:1300,height:900});
    await capture("merged");
    locale={mode:"auto",effective:"en",system:"en"};
    await page.reload();
    await $("connected").waitFor();
    assert.equal(await $("language").inputValue(),"auto");
    assert.equal(await page.locator("html").getAttribute("lang"),"en");
    assert.equal(await $("savedHeading").innerText(),"Chat repository URL");
    assert.equal(await $("scope").innerText(),"all authorized projects");
    assert.equal(await $("last").innerText(),"Never");
    await choose("zh");
    await choose("auto");
    assert.equal(await $("savedHeading").innerText(),"Chat repository URL");
    assert.equal(actions.filter(a=>a==="restore").length,3);
    assert.deepEqual(errors,[]);
    console.log("Recovery page passed: optional password setup, backup, Gitee, restore, retry, merge, responsive layout, locale auto/manual, failed save, input preservation");
  } finally {
    await browser.close();
  }
}
test().catch(error=>{console.error(error.message);process.exitCode=1;});
