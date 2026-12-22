const {chromium}=require("../qa-results/webcheck/node_modules/playwright-core");
const assert=require('node:assert/strict');
(async()=>{
 const browser=await chromium.launch({executablePath:'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',headless:true,args:['--disable-background-networking','--no-first-run']});
 try{
 const p=await browser.newPage({viewport:{width:1250,height:840}}),errors=[];
 p.on('pageerror',e=>errors.push(e.message));
 p.on('request',r=>{if(!r.url().startsWith('file:'))errors.push(r.url())});
 await p.goto(require('url').pathToFileURL(require('path').resolve('dist/偏航复审.html')).href);
 await p.screenshot({path:'qa-results/webcheck/paired8.png'});
 assert.match(await p.innerText('#goal'),/精彩对局/);
 await p.click('nav button[data-stage=check]');
 assert.equal(await p.locator('.quote').first().innerText(),await p.locator('.quote').last().innerText());
 await p.click('#reveal');
 assert.equal(await p.locator('.risk').count(),1);
 await p.click('#next');
 assert.equal(await p.locator('.answer').count(),0);
 await p.click('#prev');
 for(const width of [1250,390]){
  await p.setViewportSize({width,height:840});
  const total=await p.evaluate(()=>{
   let total=0;
   for(let i=1;i<=25;i++)for(let j=1;j<=4;j++){
    el('pick').selectedIndex=i;el('filter').selectedIndex=j;refresh();
    if(pairs.length!==2)throw Error('filter');
    for(let k=0;k<pairs.length;k++){
     index=k;open=true;
     for(const s of stages){
      stage=s;render();
      if(document.querySelectorAll('.risk').length!==1||document.querySelectorAll('.safe').length!==1||document.body.scrollWidth>window.innerWidth)throw Error([i,j,k,s]);
      total++;
     }
    }
   }return total;
  });
  console.log('PASS',width,total);
 }
 await p.screenshot({path:'qa-results/webcheck/paired-mobile8.png',fullPage:true});
 assert.deepEqual(errors,[]);
 }finally{await browser.close()}
})().catch(e=>{console.error(e);process.exitCode=1});
