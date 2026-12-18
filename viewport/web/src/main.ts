import { createViewport, parseInkvAsync, type SimOverlay, type StudioPresetName } from './index';
import { parseSlice } from './overlay';

const canvas = document.getElementById('canvas') as HTMLCanvasElement;
const errorEl = document.getElementById('error')!;

function parseStudio(v: string | null): number | StudioPresetName | undefined {
  if (!v) return undefined;
  if (v === 'lightbox' || v === 'dark' || v === 'workshop') return v;
  const n = Number(v);
  return Number.isNaN(n) ? undefined : n;
}

async function fetchOverlay(url: string): Promise<SimOverlay> {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`overlay ${url}: ${res.status} ${res.statusText}`);
  return parseInkvAsync(await res.arrayBuffer());
}

/**
 * Shows the open prompt until a .inkb is dropped on the page or chosen, then loads it. A scene
 * that fails to load says why and the prompt stays; another dropped later replaces the first.
 */
function openFromUser(load: (bytes: ArrayBuffer) => Promise<void>): Promise<void> {
  const prompt = document.getElementById('open')!;
  const input = document.getElementById('file') as HTMLInputElement;
  prompt.hidden = false;
  return new Promise((resolve) => {
    const take = async (file: File | undefined) => {
      if (!file) return;
      try {
        await load(await file.arrayBuffer());
        prompt.hidden = true;
        errorEl.hidden = true;
        resolve();
      } catch (err) {
        errorEl.textContent = `${file.name}: ${String(err)}`;
        errorEl.hidden = false;
      }
    };
    input.addEventListener('change', () => void take(input.files?.[0]));
    window.addEventListener('dragover', (e) => {
      e.preventDefault();
      document.body.classList.add('dropping');
    });
    window.addEventListener('dragleave', () => document.body.classList.remove('dropping'));
    window.addEventListener('drop', (e) => {
      e.preventDefault();
      document.body.classList.remove('dropping');
      void take(e.dataTransfer?.files[0]);
    });
  });
}

async function main() {
  const params = new URLSearchParams(location.search);
  const vp = await createViewport(canvas, {
    studio: parseStudio(params.get('studio')),
    onStudioChange: ({ dark }) => document.body.classList.toggle('dark', dark),
    onError: (msg) => {
      errorEl.textContent = msg;
      errorEl.hidden = false;
    },
  });

  const w = window as unknown as Record<string, unknown>;
  w.__inkViewport = vp;
  w.__inkPlayer = vp.player;

  // No scene named: ask for one (a dropped or chosen .inkb), rather than fetch one that may not be there.
  const scene = params.get('scene');
  if (scene) await vp.load(scene);
  else await openFromUser((bytes) => vp.load(bytes));
  // What the native viewer's --overlay, --slice and --ghost do, so one URL opens a study on its model.
  const overlays = params.getAll('overlay');
  if (overlays.length > 0) vp.setSimOverlays(await Promise.all(overlays.map(fetchOverlay)));
  const slice = parseSlice(params.get('slice'));
  if (slice) vp.setSlicePlane(slice);
  if (params.get('ghost') === '1') vp.setPartOverrides({ '*': { ghost: true } });
  if (params.get('play') === '1') vp.setPlaying(true);

  w.__inkReady = true;
}

main().catch((err) => {
  errorEl.textContent = String(err);
  errorEl.hidden = false;
  console.error(err);
});
