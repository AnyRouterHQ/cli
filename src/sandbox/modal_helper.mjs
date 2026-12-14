// anyr sandbox helper for Modal, run as `node helper.mjs <op>` once per call.
// Request JSON on stdin (pty: env ANYR_PTY_REQ), one JSON object on stdout.
// Written against the libmodal JS SDK (npm "modal"), which is in beta. The call
// shapes below follow its README and have NOT been run against a live account.
import { ModalClient } from "modal";

const APP = "anyr-sandbox";
const IMAGE = "vllm/vllm-openai:latest";
// The agents are baked into the image: a blocked sandbox cannot npm install.
const IMAGE_STEPS = [
  "ENTRYPOINT []",
  "RUN apt-get update && apt-get install -y --no-install-recommends curl git nodejs npm ca-certificates && rm -rf /var/lib/apt/lists/*",
  "RUN npm install -g @anthropic-ai/claude-code opencode-ai",
];

const modal = new ModalClient();
const out = (o) => process.stdout.write(JSON.stringify(o) + "\n");
const b64 = (u8) => Buffer.from(u8).toString("base64");

async function stdinText() {
  let s = "";
  for await (const c of process.stdin) s += c;
  return s;
}

async function sandbox(id) {
  return await modal.sandboxes.fromId(id);
}

async function exec(req, opts) {
  const sb = await sandbox(req.id);
  const p = await sb.exec(req.argv, { env: req.env || {}, mode: "binary", ...opts });
  return { sb, p };
}

async function main() {
  const op = process.argv[2];
  if (op === "pty") {
    const req = JSON.parse(process.env.ANYR_PTY_REQ);
    const { p } = await exec(req, { pty: true });
    const w = p.stdin.getWriter();
    if (process.stdin.isTTY) process.stdin.setRawMode(true);
    process.stdin.on("data", (d) => w.write(d));
    (async () => { for await (const c of p.stdout) process.stdout.write(c); })();
    const code = await p.wait();
    if (process.stdin.isTTY) process.stdin.setRawMode(false);
    process.exit(code);
  }
  const req = JSON.parse(await stdinText());
  if (op === "create") {
    const app = await modal.apps.fromName(APP, { createIfMissing: true });
    const image = modal.images.fromRegistry(IMAGE).dockerfileCommands(IMAGE_STEPS);
    const volume = await modal.volumes.fromName(req.volume, { createIfMissing: true });
    const params = {
      command: ["sleep", "infinity"],
      volumes: { "/models": volume },
      blockNetwork: req.block_network,
      timeoutMs: Math.round(req.max_hours * 3600 * 1000),
      idleTimeoutMs: req.idle_stop_mins * 60 * 1000,
    };
    if (req.gpu) params.gpu = req.gpu;
    if (req.region) params.regions = [req.region];
    const sb = await modal.sandboxes.create(app, image, params);
    out({ id: sb.sandboxId });
  } else if (op === "exec") {
    const { p } = await exec(req, {});
    if (req.stdin_b64) {
      const w = p.stdin.getWriter();
      await w.write(Buffer.from(req.stdin_b64, "base64"));
      await w.close();
    }
    const [so, se] = await Promise.all([p.stdout.readBytes(), p.stderr.readBytes()]);
    out({ code: await p.wait(), stdout_b64: b64(so), stderr_b64: b64(se) });
  } else if (op === "list") {
    const app = await modal.apps.fromName(APP, { createIfMissing: true });
    const rows = [];
    for await (const sb of modal.sandboxes.list({ appId: app.appId })) {
      rows.push({ id: sb.sandboxId });
    }
    out({ sandboxes: rows });
  } else if (op === "destroy") {
    const sb = await sandbox(req.id);
    await sb.terminate();
    out({});
  } else {
    throw new Error("unknown op " + op);
  }
}

main().catch((e) => {
  process.stderr.write(String((e && e.message) || e) + "\n");
  process.exit(1);
});
