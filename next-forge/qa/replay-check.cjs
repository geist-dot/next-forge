// Run from next-forge after installing playwright-core in the ignored QA directory.
const {chromium}=require("../qa-results/webcheck/node_modules/playwright-core");
const assert=require("node:assert/strict");
(async()=>{
 const browser=await chromium.launch({executablePath:"C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",headless:true,args:["--disable-background-networking","--no-first-run"]});
 try{
 const page=await browser.newPage({viewport:{width:1310,height:850}});
 page.setDefaultTimeout(3000);
 const problems=[];
 page.on("pageerror",e=>problems.push(e.message));
 page.on('request',r=>{if(!r.url().startsWith('file:'))problems.push('external request')});
 await page.goto(require("url").pathToFileURL(require("path").resolve("dist/真实施工复盘.html")).href);
 const txt=s=>page.locator(s).innerText();
 console.log(await txt('#item'),await txt('#info').then(t=>t.slice(0,115)));
 await page.screenshot({path:'qa-results/webcheck/desktop.png'});
 assert.match(await txt('#item'),/^#111.*exec_command/);
 assert.match(await txt('#info'),/3 次收取，共 229 字节/);
 await page.getByText('续取 #123').click();assert.match(await txt('#item'),/write_stdin/);
 await page.getByText('原命令 #111').click();await page.getByText('外层结果进入请求 #143').click();
 assert.match(await txt('#item'),/WebSocket/);
 for(const width of [1310,390]){
  await page.setViewportSize({width,height:830});
  for(let i=0;i<4;i++){
   await page.locator('#scenarios button').nth(i).click();
   console.log(width,i,await txt('#item'),await txt('#fact'));
   if(i===2){
    assert.match(await txt('#info'),/9b7f9965dc6d0fa0/);
    assert.match(await txt('#info'),/00f93ab493a9dfbb/);
    assert.match(await txt('#info'),/audit.txt/);
   }
   if(i===3){
    await page.getByText('#10 移除').click();
    assert.match(await txt('#item'),/tmp-renamed.txt/);
   }
   if(width===390&&i===1)await page.screenshot({path:'qa-results/webcheck/mobile.png',fullPage:true});
   assert.equal(await page.locator('#plot .strip button').count(),[13,24,16,13][i]);
   for(let j=0;j<(i===3?4:3);j++){
    await page.locator('#filters button').nth(j).click();
    const visible=await page.locator('#list .row').count();
    assert.ok(visible>0);
    for(let k=0;k<visible;k++) {
     const row=page.locator('#list .row').nth(k);const id=await row.locator('span').innerText();
     await row.evaluate(b=>b.click());
     assert.equal((await txt('#item')).split(/\s+/)[0],id);
     assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth),width);
     assert.doesNotMatch(await txt('.details'), /undefined|NaN|空值/);
    }
   }
   await page.locator('#plot button').first().click();
   assert.match(await txt('#item'),/WebSocket/);
  }
 }
 await page.goto(require("url").pathToFileURL(require("path").resolve("dist/平台实测.html")).href);
 for(const width of [1310,390]){
   await page.setViewportSize({width,height:890});
   for(let j=0;j<3;j++){
     await page.locator('.track button').nth(j).click();
     assert.equal(await page.locator('#requests button').count(),[4,4,3][j]);
     for(let k=0;k<[4,4,3][j];k++){
       await page.locator('#requests button').nth(k).click();
       assert.match(await txt('#detail'),k===0?/输入 3 /:/追溯到请求 #3/);
       assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth),width);
     }
   }
   for(let j=0;j<4;j++){
     await page.locator('#files button').nth(j).click();
     assert.equal(await txt('#filename'),['choice.py','readme.txt','review.txt','tag.txt'][j]);
     assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth),width);
   }
   await page.locator('#files button').first().click();
   await page.locator('#requests button').first().click();
   assert.doesNotMatch(await txt('main'), /undefined|NaN/);
   await page.screenshot({path:'qa-results/webcheck/platform-'+width+'.png',fullPage:true});
   console.log('PASS platform',width,'3 rounds, 11 requests, 4 paths');
 }
 assert.deepEqual(problems,[]);console.log('PASS offline browser checks');
 } finally{await browser.close()}
})().catch(e=>{console.error(e);process.exitCode=1})
