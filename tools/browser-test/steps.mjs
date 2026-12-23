// Usage: node tools/browser-test/steps.mjs URL OUT_DIR 'JSON steps'
// Steps: ["click",x,y] ["rclick",x,y] ["shift-click",x,y] ["shift-rclick",x,y] ["drag",x1,y1,x2,y2] ["mdown",x,y] ["mmove",x,y] ["mup"] ["key",code] ["wheel",x,y,n] ["wait",ms] ["shot",name]
import puppeteer from "puppeteer-core";
const [url, out, stepsJson] = process.argv.slice(2);
const browser = await puppeteer.launch({ executablePath: "/usr/bin/brave-browser", headless: true,
  args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--no-first-run"], defaultViewport: { width: 1280, height: 720 } });
const page = await browser.newPage();
page.on("console", (m) => { if (!/not used/.test(m.text())) console.log(`[console.${m.type()}] ${m.text()}`); });
page.on("pageerror", (e) => { if (!/register_plugin/.test(e.message)) console.log(`[pageerror] ${e.message}`); });
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
await page.goto(url, { waitUntil: "load" });
await wait(2500);
await page.focus("#glcanvas");
const click = async (x, y, button = "left") => {
  await page.mouse.move(x, y); await wait(80);
  await page.mouse.down({ button }); await wait(80);
  await page.mouse.up({ button }); await wait(80);
};
for (const [op, ...a] of JSON.parse(stepsJson)) {
  if (op === "click") await click(a[0], a[1]);
  else if (op === "rclick") await click(a[0], a[1], "right");
  else if (op === "shift-rclick") { await page.keyboard.down("ShiftLeft"); await click(a[0], a[1], "right"); await page.keyboard.up("ShiftLeft"); }
  else if (op === "shift-click") { await page.keyboard.down("ShiftLeft"); await click(a[0], a[1]); await page.keyboard.up("ShiftLeft"); }
  else if (op === "drag") { await page.mouse.move(a[0], a[1]); await wait(80); await page.mouse.down(); await wait(80); await page.mouse.move(a[2], a[3], { steps: 8 }); await wait(80); await page.mouse.up(); await wait(80); }
  else if (op === "mdown") { await page.mouse.move(a[0], a[1]); await wait(80); await page.mouse.down(); await wait(80); }
  else if (op === "mmove") { await page.mouse.move(a[0], a[1], { steps: 8 }); await wait(80); }
  else if (op === "mup") { await page.mouse.up(); await wait(80); }
  else if (op === "key") { await page.keyboard.press(a[0]); await wait(100); }
  else if (op === "wheel") { await page.mouse.move(a[0], a[1]); for (let i = 0; i < a[2]; i++) { await page.mouse.wheel({ deltaY: -100 }); await wait(50); } }
  else if (op === "wait") await wait(a[0]);
  else if (op === "shot") await page.screenshot({ path: `${out}/${a[0]}.png` });
}
await browser.close();
