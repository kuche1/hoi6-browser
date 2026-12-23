// Multiplayer test: several players, each in their own browser session.
// Usage: node tools/browser-test/multi.mjs URL OUT_DIR PLAYERS 'JSON steps'
// Each step starts with the player's number (0-based), then the same ops
// as steps.mjs: [0,"click",x,y] [1,"key","Space"] [0,"shot","name"]; and
// ["wait",ms] for everyone.
import puppeteer from "puppeteer-core";
const [url, out, players, stepsJson] = process.argv.slice(2);
const browser = await puppeteer.launch({ executablePath: "/usr/bin/brave-browser", headless: true,
  args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--no-first-run",
    "--disable-background-timer-throttling", "--disable-renderer-backgrounding",
    "--disable-backgrounding-occluded-windows"],
  defaultViewport: { width: 1280, height: 720 } });
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const pages = [];
for (let i = 0; i < Number(players); i++) {
  const context = await browser.createBrowserContext();
  const page = await context.newPage();
  page.on("console", (m) => { if (!/not used/.test(m.text())) console.log(`[${i} console.${m.type()}] ${m.text()}`); });
  page.on("pageerror", (e) => { if (!/register_plugin/.test(e.message)) console.log(`[${i} pageerror] ${e.message}`); });
  await page.goto(url, { waitUntil: "load" });
  pages.push(page);
}
await wait(2500);
const click = async (page, x, y, button = "left") => {
  await page.mouse.move(x, y); await wait(80);
  await page.mouse.down({ button }); await wait(80);
  await page.mouse.up({ button }); await wait(80);
};
for (const step of JSON.parse(stepsJson)) {
  if (step[0] === "wait") { await wait(step[1]); continue; }
  const [who, op, ...a] = step;
  const page = pages[who];
  await page.bringToFront();
  if (op === "click") await click(page, a[0], a[1]);
  else if (op === "rclick") await click(page, a[0], a[1], "right");
  else if (op === "drag") { await page.mouse.move(a[0], a[1]); await wait(80); await page.mouse.down(); await wait(80); await page.mouse.move(a[2], a[3], { steps: 8 }); await wait(80); await page.mouse.up(); await wait(80); }
  else if (op === "key") { await page.keyboard.press(a[0]); await wait(100); }
  else if (op === "wheel") { await page.mouse.move(a[0], a[1]); for (let i = 0; i < a[2]; i++) { await page.mouse.wheel({ deltaY: -100 }); await wait(50); } }
  else if (op === "close") { await page.close(); }
  else if (op === "shot") await page.screenshot({ path: `${out}/${a[0]}.png` });
}
await browser.close();
