// Pictures a second, counted so that the browser's own clock cannot pass for the viewer's speed.
//
// Chrome slows its ticks (requestAnimationFrame) by itself where it sees nothing change on the page, as when a headless
// one draws to a texture in place of its canvas (`drawOffscreen`): 60 a second fell to 15 within 8 s, the GPU idle, and was
// published as the viewer's. So the page is kept changing, its ticks are told beside the pictures, and a
// count is refused where the clock was slow with nothing being drawn, just before or just after.
//
//   const page = await context.newPage();        // Playwright's; Puppeteer's `evaluateOnNewDocument` for `addInitScript`
//   await page.addInitScript(drawOffscreen);     // only where a headless canvas fails: an RTX 3080 (ISSUES.md)
//   await page.goto('…/?scene=/scene.inkb');
//   const { pictures, ticks, gpuMs } = await countPictures(page, 10, { turn: true });
//
// Ticks that fall while it draws, with the clock sound before and after, are the viewer's doing: it holds the browser up.

/** Run before the page's scripts: every canvas is drawn to a texture of its own, never shown. */
export function drawOffscreen() {
  const textures = new WeakMap();
  const configs = new WeakMap();
  const context = GPUCanvasContext.prototype;
  context.configure = function (config) { configs.set(this, config); };
  context.unconfigure = () => {};
  context.getCurrentTexture = function () {
    const { device, format } = configs.get(this);
    const { width, height } = this.canvas;
    let made = textures.get(this);
    if (!made || made.device !== device || made.texture.width !== width || made.texture.height !== height) {
      const usage = GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_SRC | GPUTextureUsage.COPY_DST;
      textures.set(this, (made = { device, texture: device.createTexture({ size: [width, height], format, usage }) }));
    }
    return made.texture;
  };
}

/**
 * The pictures the page's viewer (`window.__inkPlayer`) has drawn, each counted when the GPU is done with it, in every
 * second of `seconds`: as it is, or turned a little every tick (`turn`), or playing (`play`). Throws where the browser's
 * clock was slow by itself.
 */
export async function countPictures(page, seconds, { turn = false, play = false, awake = true } = {}) {
  const got = await page.evaluate(async ({ seconds, turn, play, awake }) => {
    const player = window.__inkPlayer;
    const now = () => performance.now();
    const wait = (ms) => new Promise((r) => setTimeout(r, ms));
    const ticks = [];
    const done = [];
    const gpu = [];
    let counting = true;
    const mark = document.createElement('div');
    mark.style.cssText = 'position:fixed;left:0;top:0;width:4px;height:4px;background:gray;z-index:99999';
    document.body.append(mark);
    let turning = false;
    const tick = () => {
      if (!counting) return;
      ticks.push(now());
      if (awake) mark.style.opacity = String(0.5 + (ticks.length % 50) / 100);
      if (turning) player.orbit(6, 0);
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
    const plan = player.planFrame;
    player.planFrame = function (...args) {
      const last = this.pendingWork.at(-1);
      setTimeout(async () => {
        const sent = this.pendingWork.at(-1);
        await (sent === last ? this.device.queue.onSubmittedWorkDone() : sent);
        done.push(now());
        if (this.lastGpuFrameMs !== null) gpu.push(this.lastGpuFrameMs);
      });
      return plan.apply(this, args);
    };
    const rate = (from, to) => (1000 * ticks.filter((t) => t >= from && t < to).length) / (to - from);
    // The clock with nothing drawn.
    const clock = async () => {
      const { autoLoop, playing } = player;
      Object.assign(player, { autoLoop: false, playing: false });
      await wait(100);
      const from = now();
      await wait(600);
      const ticked = rate(from, now());
      Object.assign(player, { autoLoop, playing });
      return ticked;
    };
    const { playing } = player;
    try {
      // (A page just opened is still making shaders: the count begins when the clock is sound.)
      let before = await clock();
      for (let i = 0; i < 12 && before < 55; i++) before = await clock();
      if (play) player.playing = true;
      turning = turn;
      gpu.length = 0;
      const from = now();
      await wait(1000 * seconds);
      const each = (v) => Array.from({ length: seconds }, (_, k) => v.filter((t) => t >= from + 1000 * k && t < from + 1000 * (k + 1)).length);
      const out = { pictures: each(done), ticks: each(ticks), gpuMs: gpu.sort((a, b) => a - b)[gpu.length >> 1] ?? null };
      turning = false;
      player.playing = playing;
      return { ...out, before, after: await clock() };
    } finally {
      counting = false;
      player.planFrame = plan;
      player.playing = playing;
      mark.remove();
    }
  }, { seconds, turn, play, awake });
  const slow = Math.min(got.before, got.after);
  if (slow < 50) {
    throw new Error(
      `the browser's clock was slow with nothing drawn: ${got.before.toFixed(0)} ticks a second before, ${got.after.toFixed(0)} after. ` +
        `The pictures counted (${got.pictures.join(' ')}) say nothing of the viewer.`,
    );
  }
  return got;
}
